//! Visual step filmstrip viewer for routine and bot audit frames (`list_step_frames`,
//! `get_step_frame`).
//!
//! All rendering is strictly conditional: [`strip`] returns `None` when `frames` is empty so
//! screens without visual audit frames stay unchanged.

use crate::app::App;
use crate::controls::{self, mono, words};
use crate::tokens::*;
use serde_json::{Value, json};
use weft::{Align, Cursor, Cx, El, Justify, Role, col, row, wrap_row};

/// Resource key for the active `list_step_frames` response.
pub const LIST_KEY: &str = "filmstrip:list";
/// Resource key for the active `get_step_frame` response.
pub const FRAME_KEY: &str = "filmstrip:frame";
/// Element key of the mounted filmstrip panel.
pub const PANEL: &str = "filmstrip-panel";
/// Element key of the previous-frame scrubber button.
pub const PREV: &str = "filmstrip-prev";
/// Element key of the next-frame scrubber button.
pub const NEXT: &str = "filmstrip-next";
/// Element key of the refresh button.
pub const REFRESH: &str = "filmstrip-refresh";
/// Height of the picture of the selected frame.
const PICTURE_H: f32 = TIP_W;
/// Element key of the close button.
pub const CLOSE: &str = "filmstrip-close";

/// Window state for the mounted step filmstrip drawer.
#[derive(Debug, Default)]
pub struct Page {
    pub open: bool,
    pub bot: Option<String>,
    pub conversation: Option<String>,
    pub routine_id: Option<String>,
    pub frames: Vec<StepFrame>,
    pub selected: Option<String>,
    pub payload: Option<StepFramePayload>,
    /// The picture of `payload`, made once when it arrives: `None` if its data is not an image.
    pub picture: Option<weft::Picture>,
    pub loading_list: bool,
    pub loading_frame: bool,
    pub error: Option<String>,
    list_replies: u64,
    frame_replies: u64,
}

/// Opens the filmstrip drawer for the open conversation, or closes it if already open.
pub fn toggle_open(app: &mut App) {
    if app.filmstrip.open && app.filmstrip.routine_id.is_none() {
        close(app);
        return;
    }
    let Some(open) = app.state.open.clone() else {
        return;
    };
    app.filmstrip = Page {
        open: true,
        bot: Some(open.bot.clone()),
        conversation: open.conversation.clone(),
        routine_id: None,
        loading_list: true,
        ..Page::default()
    };
    fetch_list(app);
}

/// Opens the filmstrip drawer filtered to one routine's captured frames.
pub fn open_for_routine(app: &mut App, bot: &str, routine_id: &str) {
    app.filmstrip = Page {
        open: true,
        bot: Some(bot.to_owned()),
        conversation: None,
        routine_id: Some(routine_id.to_owned()),
        loading_list: true,
        ..Page::default()
    };
    fetch_list(app);
}

/// Closes the filmstrip drawer and clears its transient resources.
pub fn close(app: &mut App) {
    app.state.unwatch("filmstrip:");
    app.filmstrip = Page::default();
}

/// Clears filmstrip state when switching conversations or bots.
pub fn forget(app: &mut App) {
    close(app);
}

/// Reloads the filmstrip metadata list for the current target.
pub fn refresh(app: &mut App) {
    if !app.filmstrip.open {
        return;
    }
    app.filmstrip.loading_list = true;
    app.filmstrip.error = None;
    fetch_list(app);
}

fn fetch_list(app: &mut App) {
    let Some(bot) = app.filmstrip.bot.clone() else {
        return;
    };
    let mut fields = json!({"bot": bot, "limit": 50});
    if let Some(conv) = &app.filmstrip.conversation {
        fields["conversation"] = json!(conv);
    }
    if let Some(routine) = &app.filmstrip.routine_id {
        fields["routineId"] = json!(routine);
    }
    app.filmstrip.list_replies = app.state.pages.replies(LIST_KEY);
    ask(app, LIST_KEY, "list_step_frames", fields);
}

/// With no connection it is refused at once, and no line comes that would bring that.
fn ask(app: &mut App, key: &str, command: &'static str, fields: Value) {
    app.read_now(key, command, fields);
    if !app.connected() {
        after_lines(app);
    }
}

/// Selects frame `frame_id` and requests its thumbnail payload via `get_step_frame`.
pub fn select(app: &mut App, frame_id: &str) {
    let Some(bot) = app.filmstrip.bot.clone() else {
        return;
    };
    if app.filmstrip.selected.as_deref() == Some(frame_id) && app.filmstrip.payload.is_some() {
        return;
    }
    app.filmstrip.selected = Some(frame_id.to_owned());
    app.filmstrip.payload = None;
    app.filmstrip.picture = None;
    app.filmstrip.loading_frame = true;
    app.filmstrip.frame_replies = app.state.pages.replies(FRAME_KEY);
    app.filmstrip.error = None;
    ask(
        app,
        FRAME_KEY,
        "get_step_frame",
        json!({"bot": bot, "frameId": frame_id}),
    );
}

/// Scrubs backward (`delta < 0`) or forward (`delta > 0`) through the loaded filmstrip frames.
pub fn step(app: &mut App, delta: isize) {
    if app.filmstrip.frames.is_empty() {
        return;
    }
    let current = app
        .filmstrip
        .selected
        .as_deref()
        .and_then(|id| app.filmstrip.frames.iter().position(|f| f.id == id))
        .unwrap_or(0);
    let len = app.filmstrip.frames.len() as isize;
    let next = (current as isize + delta).clamp(0, len - 1) as usize;
    let next_id = app.filmstrip.frames[next].id.clone();
    select(app, &next_id);
}

/// Syncs `list_step_frames` and `get_step_frame` replies into [`App::filmstrip`].
pub fn after_lines(app: &mut App) {
    if !app.filmstrip.open {
        return;
    }
    let list_now = app.state.pages.replies(LIST_KEY);
    if list_now != app.filmstrip.list_replies {
        app.filmstrip.list_replies = list_now;
        app.filmstrip.loading_list = false;
        if let Some(err) = app.state.pages.error(LIST_KEY) {
            app.filmstrip.error = Some(err.to_owned());
        } else if let Some(val) = app.state.pages.get(LIST_KEY).cloned() {
            app.filmstrip.error = None;
            let frames = parse_frames(&val);
            let keep = app
                .filmstrip
                .selected
                .as_deref()
                .filter(|id| frames.iter().any(|f| f.id == *id))
                .map(str::to_owned);
            let auto = keep.or_else(|| frames.first().map(|f| f.id.clone()));
            app.filmstrip.frames = frames;
            if let Some(id) = auto {
                select(app, &id);
            } else {
                app.filmstrip.selected = None;
                app.filmstrip.payload = None;
                app.filmstrip.picture = None;
                app.filmstrip.loading_frame = false;
            }
        }
    }
    let frame_now = app.state.pages.replies(FRAME_KEY);
    if frame_now != app.filmstrip.frame_replies {
        app.filmstrip.frame_replies = frame_now;
        app.filmstrip.loading_frame = false;
        if let Some(err) = app.state.pages.error(FRAME_KEY) {
            app.filmstrip.error = Some(err.to_owned());
        } else if let Some(val) = app.state.pages.get(FRAME_KEY).cloned() {
            app.filmstrip.payload = parse_frame_payload(&val);
            app.filmstrip.picture = app
                .filmstrip
                .payload
                .as_ref()
                .and_then(|p| crate::attach::unbase64(&p.data))
                .filter(|bytes| weft::Picture::validate_bytes(bytes).is_ok())
                .map(weft::Picture::from_bytes);
        }
    }
}

/// One captured visual step in a routine or bot audit filmstrip (`list_step_frames`).
///
/// Holds bounded metadata only — never host filesystem paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepFrame {
    pub id: String,
    pub step_index: u32,
    pub label: String,
    pub mime: String,
    pub bytes: u64,
    pub sha256: String,
    pub at_ms: u64,
}

/// One fetched visual step payload (`get_step_frame`): bounded metadata and encoded image bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepFramePayload {
    pub frame: StepFrame,
    pub data: String,
}

fn parse_one_frame(item: &Value) -> Option<StepFrame> {
    let obj = item.as_object()?;
    let id = obj.get("id")?.as_str()?.trim();
    if id.is_empty() {
        return None;
    }
    let step_index = obj
        .get("stepIndex")
        .or_else(|| obj.get("step_index"))
        .and_then(Value::as_u64)
        .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX));
    let label = obj
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mime = obj
        .get("mime")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let bytes = obj.get("bytes").and_then(Value::as_u64).unwrap_or(0);
    let sha256 = obj
        .get("sha256")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let at_ms = obj
        .get("atMs")
        .or_else(|| obj.get("at_ms"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Some(StepFrame {
        id: id.to_owned(),
        step_index,
        label,
        mime,
        bytes,
        sha256,
        at_ms,
    })
}

/// Parses a `list_step_frames` response (`{ "frames": [...] }`).
///
/// Malformed entries and unexpected fields (such as host paths) are ignored without panicking.
pub fn parse_frames(value: &Value) -> Vec<StepFrame> {
    value
        .get("frames")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(parse_one_frame).collect())
        .unwrap_or_default()
}

/// Parses a `get_step_frame` response containing frame metadata and base64 image data.
///
/// Accepts either flat fields (`{ "id": ..., "data": ... }`) or a nested `"frame"` object.
/// Returns `None` on malformed or incomplete payloads without panicking.
pub fn parse_frame_payload(value: &Value) -> Option<StepFramePayload> {
    let obj = value.as_object()?;
    let frame_val = obj.get("frame").unwrap_or(value);
    let frame = parse_one_frame(frame_val)?;
    let data = obj
        .get("data")
        .or_else(|| obj.get("dataBase64"))
        .and_then(Value::as_str)?
        .trim();
    if data.is_empty() {
        return None;
    }
    Some(StepFramePayload {
        frame,
        data: data.to_owned(),
    })
}

/// Formats a byte count in human-readable `B`, `KB`, or `MB` units.
pub fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < MB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    }
}

fn step_number(frame: &StepFrame) -> u32 {
    frame.step_index.saturating_add(1)
}

fn frame_meta(frame: &StepFrame) -> String {
    let size = format_bytes(frame.bytes);
    if frame.mime.is_empty() {
        size
    } else {
        format!("{} · {size}", frame.mime)
    }
}

/// Renders a declarative `weft` filmstrip of visual audit steps.
///
/// Returns `None` when `frames` is empty so existing screens without visual frames stay unchanged.
pub fn strip(frames: &[StepFrame], selected: Option<&str>, cx: &Cx) -> Option<El<App>> {
    if frames.is_empty() {
        return None;
    }
    let k = Tokens::of(cx.scheme());
    let cards: Vec<El<App>> = frames
        .iter()
        .map(|frame| {
            let active = selected.is_some_and(|id| id == frame.id);
            let step = step_number(frame);
            let badge_label = format!("#{step}");
            let title = if frame.label.is_empty() {
                format!("Step {step}")
            } else {
                frame.label.clone()
            };
            let (card_fill, badge_fill, badge_ink) = if active {
                (k.bg_current, k.bg_raised, k.fg)
            } else {
                (k.bg_soft, k.bg_soft_2, k.fg_muted)
            };
            let badge = row()
                .pad_xy(SPACE_1, SPACE_0)
                .radius(RADIUS_S)
                .fill(badge_fill)
                .child(
                    words(badge_label, SIZE_SMALL, LEADING_SMALL, badge_ink).weight(WEIGHT_STRONG),
                );
            let header = row()
                .gap(SPACE_2)
                .align(Align::Center)
                .child(badge)
                .child(words(title, SIZE_UI, LEADING, k.fg).weight(500));
            let id_for_press = frame.id.clone();
            col()
                .key(format!("filmstrip-frame-{}", frame.id))
                .role(Role::Button)
                .label(format!("Step #{step}: {}", frame.label))
                .pad_xy(SPACE_3, SPACE_2)
                .gap(SPACE_1)
                .radius(RADIUS_M)
                .fill(card_fill)
                .hover_fill(if active { card_fill } else { k.bg_hover })
                .cursor(Cursor::Pointer)
                .focusable()
                .focus_ring(k.accent)
                .on_press(move |app: &mut App| select(app, &id_for_press))
                .child(header)
                .child(words(
                    frame_meta(frame),
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.fg_muted,
                ))
        })
        .collect();

    Some(
        wrap_row()
            .key("filmstrip-strip")
            .role(Role::Group)
            .label("Step filmstrip")
            .gap(SPACE_2)
            .line_gap(SPACE_2)
            .children(cards),
    )
}

/// Renders bounded metadata details for one selected visual audit step.
pub fn detail(frame: &StepFrame, cx: &Cx) -> El<App> {
    let k = Tokens::of(cx.scheme());
    let step = step_number(frame);
    let title = if frame.label.is_empty() {
        format!("Step #{step}")
    } else {
        format!("#{step} · {}", frame.label)
    };
    let mut card = col()
        .key(format!("filmstrip-detail-{}", frame.id))
        .pad_xy(SPACE_3, SPACE_2)
        .gap(SPACE_1)
        .radius(RADIUS_M)
        .fill(k.bg_soft)
        .child(words(title, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG))
        .child(words(
            frame_meta(frame),
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    if !frame.sha256.is_empty() {
        let short: String = frame.sha256.chars().take(12).collect();
        card = card.child(mono(
            &format!("sha256:{short}"),
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    }
    card
}

/// Renders the mounted filmstrip drawer when open; returns `None` when closed so existing screens
/// without an open filmstrip stay unchanged.
pub fn panel(app: &App, cx: &Cx, k: &Tokens) -> Option<El<App>> {
    if !app.filmstrip.open {
        return None;
    }
    let total = app.filmstrip.frames.len();
    let idx = app
        .filmstrip
        .selected
        .as_deref()
        .and_then(|id| app.filmstrip.frames.iter().position(|f| f.id == id));
    let can_prev = idx.is_some_and(|i| i > 0);
    let can_next = idx.is_some_and(|i| i + 1 < total);
    let counter = match (idx, total) {
        (Some(i), n) if n > 0 => format!("{} / {n}", i + 1),
        _ => format!("{total} frames"),
    };

    let head = row()
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .gap(SPACE_2)
        .child(
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .child(words("Step filmstrip", SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG))
                .child(words(counter, SIZE_SMALL, LEADING_SMALL, k.fg_muted)),
        )
        .child(
            row()
                .gap(SPACE_1)
                .align(Align::Center)
                .child(
                    controls::small(k, PREV.to_owned(), "Previous frame", "Prev", !can_prev)
                        .on_press(|app: &mut App| step(app, -1)),
                )
                .child(
                    controls::small(k, NEXT.to_owned(), "Next frame", "Next", !can_next)
                        .on_press(|app: &mut App| step(app, 1)),
                )
                .child(
                    controls::ghost(
                        k,
                        REFRESH.to_owned(),
                        "Refresh filmstrip",
                        "Refresh",
                        app.filmstrip.loading_list,
                    )
                    .on_press(|app: &mut App| refresh(app)),
                )
                .child(
                    controls::ghost(k, CLOSE.to_owned(), "Close filmstrip", "Close", false)
                        .on_press(|app: &mut App| close(app)),
                ),
        );

    let mut box_el = col()
        .key(PANEL)
        .role(Role::Group)
        .label("Step filmstrip")
        .gap(SPACE_2)
        .pad(SPACE_4)
        .radius(RADIUS_L)
        .fill(k.bg_soft)
        .child(head);

    if let Some(err) = &app.filmstrip.error {
        box_el =
            box_el.child(words(err.clone(), SIZE_SMALL, LEADING_SMALL, k.danger).role(Role::Alert));
    } else if app.filmstrip.loading_list && app.filmstrip.frames.is_empty() {
        box_el = box_el.child(words(
            "Loading step frames…",
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    } else if let Some(cards) = strip(&app.filmstrip.frames, app.filmstrip.selected.as_deref(), cx)
    {
        box_el = box_el.child(cards);
        if let Some(i) = idx {
            let selected_frame = &app.filmstrip.frames[i];
            box_el = box_el.child(detail(selected_frame, cx));
            if app.filmstrip.loading_frame {
                box_el = box_el.child(words(
                    "Loading thumbnail…",
                    SIZE_SMALL,
                    LEADING_SMALL,
                    k.fg_muted,
                ));
            } else if let Some(picture) = &app.filmstrip.picture {
                box_el = box_el.child(
                    weft::image::<App>(picture)
                        .key("filmstrip-picture")
                        .label(format!("Step frame {}", frame_meta(selected_frame)))
                        .fit(weft::ImageFit::Contain)
                        .w_full()
                        .h(PICTURE_H),
                );
            } else if app.filmstrip.payload.is_some() {
                box_el = box_el.child(
                    words(
                        "This frame is not a picture that can be shown.",
                        SIZE_SMALL,
                        LEADING_SMALL,
                        k.fg_muted,
                    )
                    .key("filmstrip-payload-unreadable")
                    .role(Role::Status),
                );
            }
        }
    } else {
        box_el = box_el.child(words(
            "No visual step frames captured yet.",
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    }

    Some(box_el)
}
