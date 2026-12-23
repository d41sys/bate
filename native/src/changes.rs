//! What a bot changed: the Undo of a write in the conversation, the "Changed N files" line under
//! a run, and the pane that lists the files a conversation's turns wrote, each opening to a diff
//! that can be commented on (`Changes.tsx`, `Pane.tsx`; `.pane`, `.changes`, `.diff` and `.undo`
//! of `style.css`).
//!
//! The pane is a column beside the sheet, or, in a narrow window, a sheet over it with a scrim
//! (`pane.ts`). The files and their lines are the rows of one list, so a long diff builds only
//! what is on view. Nothing here changes a file: the service's `undo_change` does, and the
//! comments go back to the bot as a message.

pub(crate) mod diff;

use crate::app::App;
use crate::chat::{self, Call};
use crate::controls::{self, Tip, mono, words};
use crate::forms;
use crate::icons::{Glyph, sign_icon};
use crate::resource::Resource;
use crate::tokens::*;
use diff::{Comment, Kind, Row};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use weft::{
    Act, Align, ColorExt, Cursor, Cx, DragPhase, Edges, El, Placement, Rect, Role, Shadow, Side,
    col, el, list, row, text_area, wrap_row,
};

type V = El<App>;

/// The pane's width at first, in px (`Pane.tsx`).
pub const PANE_W: f32 = 480.0;
/// The least the pane is, and the least the conversation keeps beside it; below the two and the
/// sidebar together the pane floats over the conversation (`pane.ts`).
pub const MIN_PANE: f32 = 240.0;
pub const MIN_CHAT: f32 = 340.0;
/// The sidebar's width as `pane.ts` counts it.
pub const SIDEBAR: f32 = 280.0;
/// A floating pane is at most this share of the window.
pub const OVERLAY_SHARE: f32 = 0.9;
/// How far the arrow keys move the pane's edge, in px.
const GRIP_STEP: f32 = 24.0;
/// A list this short has its files open at first.
pub const OPEN_AT_FIRST: usize = 5;
/// What a monospace character is, as a share of its size: `1ch` of the system's monospace font
/// (`ui-monospace`), which is 1266 of its 2048 units to the em.
pub const MONO_ADVANCE: f32 = 1266.0 / 2048.0;
/// How many `ch` a line number's column is at least.
const NUMBER_CH: f32 = 5.0;
/// How many comments' rows show before the list scrolls: `max-height: row-h * 3`.
const COMMENT_ROWS: f32 = 3.0;

/// The keys the pane and its parts are drawn and read under.
pub const PANE: &str = "pane";
pub const SCRIM: &str = "pane-scrim";
pub const CLOSE: &str = "pane-close";
pub const GRIP: &str = "pane-grip";
pub const RELOAD: &str = "changes-reload";
const LIST: &str = "changes:list";
const FILES: &str = "changes:file:";
const SEND: &str = "changes:send";
const COMPOSE: &str = "changes:compose:";
const TURN_PREVIEW_KEY: &str = "turn-undo:preview";
const TURN_UNDO_KEY: &str = "turn-undo:run";

/// The conversation the pane is about.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Subject {
    bot: String,
    conversation: Option<String>,
}

impl Subject {
    fn fields(&self) -> Value {
        let mut fields = json!({"bot": self.bot});
        if let Some(conversation) = &self.conversation {
            fields["conversation"] = json!(conversation);
        }
        fields
    }

    /// What the kept comments of the conversation are known by.
    fn id(&self) -> String {
        format!(
            "{}-{}",
            self.bot,
            self.conversation.as_deref().unwrap_or("")
        )
    }
}

/// The lines being written about in one file: rows `from` to `to`, and the row a shift-click or a
/// drag began at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Range {
    from: usize,
    to: usize,
    anchor: usize,
}

/// A drag with the pointer over the numbers of a file's lines, from the row it began at.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Drag {
    path: String,
    from: usize,
    to: usize,
}

/// Outcome of the latest Undo request in this conversation, shown in the Changes pane.
#[derive(Debug, Clone, PartialEq, Eq)]
enum UndoNotice {
    Reverted,
    Conflict,
    Failed(String),
}

#[derive(Debug, Default)]
pub struct Page {
    open: Option<Subject>,
    /// The width the person dragged the pane to.
    want: Option<f32>,
    /// The width the pane had when a drag of its grip began.
    grip: Option<f32>,
    /// Reload takes it up: the files are listed and read again.
    round: u32,
    /// Changes whenever the rows of the list are other rows, so that the list is built afresh.
    epoch: u64,
    /// The full path of the file the pane was asked to show: it is listed first, and open.
    focus: Option<String>,
    /// Files the person opened or folded since the list came.
    folded: HashMap<String, bool>,
    /// Files whose diff was asked for since the list came.
    asked: HashSet<String>,
    /// The diffs that came, as rows.
    parsed: HashMap<String, Rc<Vec<Row>>>,
    /// How many replies the window had when `parsed` was made.
    seen: u64,
    composing: HashMap<String, Range>,
    drag: Option<Drag>,
    comments: HashMap<String, Vec<Comment>>,
    store: Option<PathBuf>,
    made: u64,
    sending: bool,
    sent: bool,
    failed: Option<String>,
    undo_pending: Option<String>,
    undo_notice: Option<UndoNotice>,
    turn_undo_id: Option<String>,
    turn_undo_preview: Option<crate::state::TurnUndoPreview>,
    turn_undo_loading: bool,
    turn_undo_preview_replies: u64,
    turn_undo_pending: Option<String>,
    turn_undo_error: Option<String>,
    turn_undo_notice: Option<String>,
}

impl Page {
    /// Comments are kept in a file for each conversation under `dir`, so that they outlast the
    /// window, as the page keeps them in `localStorage`.
    pub fn keep_in(&mut self, dir: PathBuf) {
        self.store = Some(dir);
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    fn file_of(&self, id: &str) -> Option<PathBuf> {
        let name: String = id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.store
            .as_ref()
            .map(|dir| dir.join(format!("{name}.json")))
    }

    fn load(&mut self, subject: &Subject) {
        let id = subject.id();
        if self.comments.contains_key(&id) {
            return;
        }
        let kept = self
            .file_of(&id)
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice::<Vec<Comment>>(&bytes).ok())
            .unwrap_or_default();
        self.comments.insert(id, kept);
    }

    fn comments(&self) -> &[Comment] {
        self.open
            .as_ref()
            .and_then(|s| self.comments.get(&s.id()))
            .map_or(&[], Vec::as_slice)
    }

    /// The comments of the open conversation are now `kept`.
    fn keep(&mut self, kept: Vec<Comment>) {
        let Some(subject) = self.open.clone() else {
            return;
        };
        let id = subject.id();
        if let Some(file) = self.file_of(&id) {
            if kept.is_empty() {
                let _ = std::fs::remove_file(file);
            } else if let Some(dir) = file.parent() {
                // A store that cannot be written only means they are not kept past this window.
                let _ = std::fs::create_dir_all(dir);
                if let Ok(bytes) = serde_json::to_vec(&kept) {
                    let _ = std::fs::write(file, bytes);
                }
            }
        }
        self.comments.insert(id, kept);
        self.sent = false;
    }

    fn is_file_open(&self, path: &str, files: usize) -> bool {
        self.folded.get(path).copied().unwrap_or_else(|| {
            files <= OPEN_AT_FIRST || self.comments().iter().any(|c| c.path == path)
        })
    }
}

// ---- Opening, closing, reading ----

fn list_resource(subject: &Subject) -> Resource {
    Resource::new(LIST, "list_changes", subject.fields(), &["history_changed"])
}

fn file_resource(subject: &Subject, path: &str) -> Resource {
    let mut fields = subject.fields();
    fields["path"] = json!(path);
    Resource::new(
        format!("{FILES}{path}"),
        "read_change",
        fields,
        &["history_changed"],
    )
}

/// The person asks to see what the bot changed in the conversation that is open.
pub fn show(app: &mut App) {
    let Some(open) = app.state.open.clone() else {
        return;
    };
    let subject = Subject {
        bot: open.bot,
        conversation: open.conversation,
    };
    if app.changes.open.as_ref() == Some(&subject) {
        return;
    }
    close(app);
    app.changes.load(&subject);
    app.changes.open = Some(subject.clone());
    app.watch(list_resource(&subject));
}

/// The person asks to see what changed in one file of the conversation that is open.
pub fn show_file(app: &mut App, path: &str) {
    show(app);
    app.changes.focus = Some(path.to_owned());
    // It may have been folded, or the list may be drawn in another order already.
    if let Some(listed) = focused(app) {
        app.changes.folded.remove(&listed);
    }
    app.changes.epoch += 1;
    after(app);
}

/// The listed file that is the one asked for, by the longest listed path that ends it.
fn focused(app: &App) -> Option<String> {
    let focus = std::path::Path::new(app.changes.focus.as_deref()?);
    files_of(app)
        .iter()
        .filter_map(|f| f["path"].as_str())
        .filter(|listed| focus.ends_with(listed))
        .max_by_key(|listed| listed.len())
        .map(str::to_owned)
}

/// The pane is closed, or another conversation is shown: what it asked for is forgotten, and so is
/// what was being written (the comments that were added are kept).
pub fn close(app: &mut App) {
    if app.changes.open.is_none() {
        return;
    }
    app.state.unwatch("changes:");
    app.forms.forget_prefix("changes:");
    let page = &mut app.changes;
    let (
        want,
        store,
        comments,
        undo_pending,
        undo_notice,
        turn_undo_id,
        turn_undo_preview,
        turn_undo_loading,
        turn_undo_preview_replies,
        turn_undo_pending,
        turn_undo_error,
        turn_undo_notice,
    ) = (
        page.want,
        page.store.take(),
        std::mem::take(&mut page.comments),
        page.undo_pending.take(),
        page.undo_notice.take(),
        page.turn_undo_id.take(),
        page.turn_undo_preview.take(),
        page.turn_undo_loading,
        page.turn_undo_preview_replies,
        page.turn_undo_pending.take(),
        page.turn_undo_error.take(),
        page.turn_undo_notice.take(),
    );
    *page = Page {
        want,
        store,
        comments,
        undo_pending,
        undo_notice,
        turn_undo_id,
        turn_undo_preview,
        turn_undo_loading,
        turn_undo_preview_replies,
        turn_undo_pending,
        turn_undo_error,
        turn_undo_notice,
        epoch: page.epoch + 1,
        made: page.made,
        ..Page::default()
    };
}

/// What is left of a conversation when another is shown: the pane, and the outcome of its Undos.
pub fn forget(app: &mut App) {
    close(app);
    app.changes.undo_pending = None;
    app.changes.undo_notice = None;
    app.changes.turn_undo_id = None;
    app.changes.turn_undo_preview = None;
    app.changes.turn_undo_loading = false;
    app.changes.turn_undo_preview_replies = 0;
    app.changes.turn_undo_pending = None;
    app.changes.turn_undo_error = None;
    app.changes.turn_undo_notice = None;
    app.state.unwatch("undo:");
    app.state.unwatch("turn-undo:");
}

/// Escape ends the comment that is being written, else closes the turn-undo preview or the pane.
/// True when it did one.
pub fn escape(app: &mut App) -> bool {
    if app.changes.turn_undo_id.is_some() {
        cancel_turn_undo(app);
        return true;
    }
    let page = &mut app.changes;
    if page.open.is_none() {
        return false;
    }
    let newest = page.composing.keys().next().cloned();
    if let Some(path) = newest {
        page.composing.remove(&path);
        page.epoch += 1;
        app.forms.forget(&format!("{COMPOSE}{path}"));
    } else {
        close(app);
    }
    true
}

/// Reload takes it up: the files are listed and read again.
fn reload(app: &mut App) {
    let Some(subject) = app.changes.open.clone() else {
        return;
    };
    app.state.unwatch(FILES);
    app.forms.forget_prefix(COMPOSE);
    let page = &mut app.changes;
    page.round += 1;
    page.epoch += 1;
    page.folded.clear();
    page.asked.clear();
    page.parsed.clear();
    page.composing.clear();
    page.drag = None;
    app.watch(list_resource(&subject));
}

/// What the window does when the service has said something: the diffs that came are read as rows,
/// the files that are open and not yet asked for are asked for, and a send that ended is told.
pub fn after(app: &mut App) {
    if let Some(change) = app.changes.undo_pending.clone() {
        let key = format!("undo:{change}");
        if !app.state.pages.saves.busy(&key) {
            let notice = match app.state.pages.saves.failure(&key) {
                Some(f) if f.code == "changed" => Some(UndoNotice::Conflict),
                Some(f) => Some(UndoNotice::Failed(f.message.clone())),
                None if app.state.pages.saves.saved(&key) => Some(UndoNotice::Reverted),
                None => None,
            };
            app.changes.undo_notice = notice;
            app.changes.undo_pending = None;
        }
    }
    if app.changes.turn_undo_id.is_some() {
        let now_replies = app.state.pages.replies(TURN_PREVIEW_KEY);
        if now_replies != app.changes.turn_undo_preview_replies {
            app.changes.turn_undo_preview_replies = now_replies;
            app.changes.turn_undo_loading = false;
            if let Some(err) = app.state.pages.error(TURN_PREVIEW_KEY) {
                app.changes.turn_undo_error = Some(err.to_owned());
                app.changes.turn_undo_preview = None;
            } else if let Some(preview) = app
                .state
                .pages
                .value::<crate::state::TurnUndoPreview>(TURN_PREVIEW_KEY)
            {
                app.changes.turn_undo_preview = Some(preview);
                app.changes.turn_undo_error = None;
            }
        }
    }
    if app.changes.turn_undo_pending.is_some() && !app.state.pages.saves.busy(TURN_UNDO_KEY) {
        app.changes.turn_undo_pending = None;
        if let Some(failure) = app.state.pages.saves.failure(TURN_UNDO_KEY) {
            app.changes.turn_undo_error = Some(failure.message.clone());
            if failure.code == "changed"
                && let Some(preview) = &mut app.changes.turn_undo_preview
            {
                preview.can_undo = false;
            }
        } else if let Some(out) = app.state.pages.saves.output(TURN_UNDO_KEY) {
            let reverted = out["reverted"].as_u64().unwrap_or(0);
            let noun = if reverted == 1 { "file" } else { "files" };
            app.changes.turn_undo_id = None;
            app.changes.turn_undo_preview = None;
            app.changes.turn_undo_error = None;
            app.changes.turn_undo_notice = Some(format!("Undid {reverted} {noun} from that turn."));
        }
    }
    let Some(subject) = app.changes.open.clone() else {
        return;
    };
    if app.changes.sending && !app.state.pages.saves.busy(SEND) {
        let page = &mut app.changes;
        page.sending = false;
        match app.state.pages.saves.error(SEND) {
            Some(why) => page.failed = Some(why.to_owned()),
            None => {
                page.keep(Vec::new());
                page.sent = true;
                page.failed = None;
            }
        }
    }
    let paths = files_of(app)
        .iter()
        .filter_map(|f| f["path"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    let taken = app.state.pages.taken();
    if taken != app.changes.seen {
        let mut parsed = HashMap::new();
        for path in &paths {
            let shown = app.state.pages.get(&format!("{FILES}{path}"));
            if let Some(shown) = shown
                && shown["kind"] == "text"
            {
                let rows = diff::parse(shown["diff"].as_str().unwrap_or_default());
                let same = app.changes.parsed.get(path).filter(|old| ***old == rows);
                parsed.insert(path.clone(), same.cloned().unwrap_or_else(|| Rc::new(rows)));
            }
        }
        let stale: Vec<String> = {
            let page = &mut app.changes;
            // Lines that are other lines than what was measured are measured again: the list is built
            // afresh. A file that comes for the first time, or again with the same lines, changes
            // nothing.
            let replaced = page
                .parsed
                .iter()
                .any(|(p, old)| parsed.get(p).is_none_or(|new| !Rc::ptr_eq(old, new)));
            let unchanged = |path: &str| {
                matches!(
                    (page.parsed.get(path), parsed.get(path)),
                    (Some(old), Some(new)) if Rc::ptr_eq(old, new)
                )
            };
            let stale: Vec<String> = page
                .composing
                .keys()
                .filter(|p| !unchanged(p.as_str()))
                .cloned()
                .collect();
            let drop_drag = page.drag.as_ref().is_some_and(|d| !unchanged(&d.path));
            if drop_drag {
                page.drag = None;
            }
            for p in &stale {
                page.composing.remove(p);
            }
            page.parsed = parsed;
            page.seen = taken;
            if replaced || !stale.is_empty() {
                page.epoch += 1;
            }
            stale
        };
        for path in stale {
            app.forms.forget(&format!("{COMPOSE}{path}"));
        }
    }
    if let Some(path) = focused(app) {
        app.changes.folded.entry(path).or_insert(true);
    }
    let wanted: Vec<String> = paths
        .iter()
        .filter(|p| app.changes.is_file_open(p, paths.len()) && !app.changes.asked.contains(*p))
        .cloned()
        .collect();
    for path in wanted {
        app.changes.asked.insert(path.clone());
        app.watch(file_resource(&subject, &path));
    }
}

fn toggle(app: &mut App, path: &str) {
    let Some(subject) = app.changes.open.clone() else {
        return;
    };
    let files = files_of(app).len();
    let open = app.changes.is_file_open(path, files);
    app.changes.folded.insert(path.to_owned(), !open);
    if !open && app.changes.asked.insert(path.to_owned()) {
        app.watch(file_resource(&subject, path));
    }
}

fn files_of(app: &App) -> &[Value] {
    app.state
        .pages
        .get(LIST)
        .and_then(|listed| listed["files"].as_array())
        .map_or(&[], Vec::as_slice)
}

// ---- Where the pane is ----

/// How wide the pane is and whether it floats over the conversation, for a window `viewport` wide.
pub fn placed(want: f32, viewport: f32) -> (f32, bool) {
    let room = viewport - SIDEBAR - MIN_CHAT;
    let wanted = want.max(MIN_PANE);
    if room < MIN_PANE {
        (wanted.min(viewport * OVERLAY_SHARE), true)
    } else {
        (wanted.min(room), false)
    }
}

/// What the pane beside the sheet takes of the row: its width and the gap before it; nothing when
/// it floats or is shut. The conversation's column has that much less.
pub fn taken(app: &App, cx: &Cx) -> f32 {
    if !app.changes.is_open() {
        return 0.0;
    }
    let (width, overlay) = placed(app.changes.want.unwrap_or(PANE_W), cx.size().0);
    if overlay { 0.0 } else { width + SPACE_2 }
}

/// A title split so that its end stays in view when it is cut: the start, and the last `keep`
/// characters.
pub fn cut_middle(title: &str, keep: usize) -> (String, String) {
    let chars: Vec<char> = title.chars().collect();
    let at = chars.len().saturating_sub(keep);
    (chars[..at].iter().collect(), chars[at..].iter().collect())
}

/// The characters of a title that stay when it is cut (`cutMiddle`).
const TITLE_END: usize = 14;

/// The pane beside the sheet, when it is open and the window is wide enough for it.
pub fn pane(app: &App, cx: &Cx, k: &Tokens) -> Option<V> {
    let (width, overlay) = frame(app, cx)?;
    if overlay {
        return None;
    }
    Some(
        row()
            .key("pane-place")
            .enter(crate::controls::slide())
            .exit(crate::controls::arrive())
            .shrink(0.0)
            .child(grip(app, k, width))
            .child(aside(app, k, width, false)),
    )
}

/// The pane over the conversation, in a window too narrow to have it beside: an overlay against
/// the window's right edge, from the top to the bottom, over the scrim that dims the rest. A press
/// outside it closes it; Escape ends a comment that is being written, else closes it. Both are
/// last in the window.
pub fn overlay(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some((width, true)) = frame(app, cx) else {
        return Vec::new();
    };
    let (window_w, window_h) = cx.size();
    // The overlay takes the press, so the scrim's own is for a key or a reader.
    let scrim = el()
        .key(SCRIM)
        .absolute()
        .left(0.0)
        .top(0.0)
        .right(0.0)
        .bottom(0.0)
        .fill(k.scrim)
        .enter(crate::controls::arrive())
        .exit(crate::controls::arrive())
        .on_press(|app: &mut App| close(app));
    let sheet = weft::overlay()
        .key("pane-place")
        .enter(crate::controls::slide())
        .exit(crate::controls::arrive())
        .anchor_rect(Rect::new(window_w, 0.0, 0.0, window_h))
        .placement(Placement::default().side(Side::Left).gap(0.0).margin(0.0))
        .initial_focus(CLOSE)
        .on_dismiss(|app: &mut App| close(app))
        .on_key(|app: &mut App, ev| ev.key == "Escape" && escape(app))
        .h(window_h)
        .child(
            row()
                .h_full()
                .child(grip(app, k, width))
                .child(aside(app, k, width, true)),
        );
    vec![scrim, sheet]
}

fn frame(app: &App, cx: &Cx) -> Option<(f32, bool)> {
    let open = app.changes.open.as_ref()?;
    app.state.bots.iter().find(|b| b.id == open.bot)?;
    Some(placed(app.changes.want.unwrap_or(PANE_W), cx.size().0))
}

/// `.pane .grip`: the gap between the two sheets, which resizes the pane when dragged (and by the
/// arrow keys).
fn grip(app: &App, k: &Tokens, width: f32) -> V {
    let _ = app;
    let handle = el()
        .key(GRIP)
        .role(Role::Generic)
        .label("Resize the pane")
        .w_full()
        .h_full()
        .radius(RADIUS_S)
        .hover_fill(k.bg_current)
        .cursor(Cursor::ResizeX)
        .focusable()
        .focus_ring(k.accent)
        .on_drag(move |app: &mut App, ev| {
            let page = &mut app.changes;
            match ev.phase {
                DragPhase::Start => page.grip = Some(width),
                DragPhase::Move => {
                    if let Some(start) = page.grip {
                        page.want = Some(start - ev.dx);
                    }
                }
                DragPhase::End => page.grip = None,
            }
        })
        .on_key(move |app: &mut App, ev| match ev.key.as_str() {
            "ArrowLeft" => {
                app.changes.want = Some(width + GRIP_STEP);
                true
            }
            "ArrowRight" => {
                app.changes.want = Some(width - GRIP_STEP);
                true
            }
            _ => false,
        });
    col()
        .w(SPACE_2)
        .shrink(0.0)
        .pad_xy(0.0, SPACE_4)
        .child(handle)
}

/// `aside.pane`: a sheet with its head, and the changes under it.
fn aside(app: &App, k: &Tokens, width: f32, overlay: bool) -> V {
    let name = app
        .changes
        .open
        .as_ref()
        .and_then(|o| app.state.bots.iter().find(|b| b.id == o.bot))
        .map_or("", |b| b.name.as_str());
    let (start, end) = cut_middle(&format!("Changes: {name}"), TITLE_END);
    let mut title = row().w(0.0).grow(1.0).align(Align::Center);
    if !start.is_empty() {
        title = title.child(
            words(start, SIZE_UI, LEADING, k.fg)
                .weight(WEIGHT_STRONG)
                .max_lines(1)
                .shrink(1.0),
        );
    }
    title = title.child(
        words(end, SIZE_UI, LEADING, k.fg)
            .weight(WEIGHT_STRONG)
            .max_lines(1)
            .shrink(0.0),
    );
    let head = row()
        .key("pane-head")
        .shrink(0.0)
        .pad_xy(0.0, SPACE_2)
        .gap(SPACE_2)
        .align(Align::Center)
        .child(title.role(Role::Heading).tip(format!("Changes: {name}")))
        .child(
            controls::button(k, CLOSE.to_owned(), "Close", false)
                .tip("Close (Esc)")
                .size(CONTROL_H, CONTROL_H)
                .radius(RADIUS_PILL)
                .center()
                .hover_fill(k.bg_hover)
                .child(sign_icon(Glyph::X, k.fg_muted))
                .on_press(|app: &mut App| close(app)),
        );
    col()
        .key(PANE)
        .role(Role::Group)
        .label("Changes")
        .w(width)
        .shrink(0.0)
        .fill(k.bg)
        // `.pane.overlay`: against the window's edge, its start corners round and its end ones square.
        .radius_corners(if overlay {
            [RADIUS_L, 0.0, 0.0, RADIUS_L]
        } else {
            [RADIUS_L; 4]
        })
        .shadows(if overlay {
            shadow_2(k.scheme)
        } else {
            shadow_0(k.scheme)
        })
        .pad_edges(Edges {
            top: 0.0,
            right: SPACE_3,
            bottom: SPACE_3,
            left: SPACE_3,
        })
        .child(head)
        .child(changes(app, k))
}

// ---- The changes ----

/// A line of the pane's quiet words, set off by `margin: var(--space-2) 0`.
fn note(k: &Tokens, s: &str) -> V {
    words(s, SIZE_UI, LEADING, k.fg_muted).pad_xy(0.0, SPACE_2)
}

fn error(k: &Tokens, s: &str) -> V {
    words(s, SIZE_UI, LEADING, k.danger)
        .role(Role::Alert)
        .pad_xy(0.0, SPACE_2)
}

/// A note or a reason in the place of a diff: its margin above, and under it what `room_after`
/// says.
fn in_place_of_diff(words: V, last: bool) -> V {
    words.pad_edges(Edges {
        top: SPACE_2,
        bottom: room_after(last),
        ..Edges::default()
    })
}

/// `.banner`: a notice on a well.
fn banner(k: &Tokens, s: &str) -> V {
    col().pad_xy(0.0, SPACE_2).child(
        col()
            .pad_xy(SPACE_4, SPACE_3)
            .radius(RADIUS_M)
            .fill(k.bg_soft)
            .child(words(s, SIZE_UI, LEADING, k.fg)),
    )
}

/// Dismissible status bar for the outcome of the latest Undo in this conversation.
fn undo_status(k: &Tokens, notice: &UndoNotice) -> V {
    let (role, fill, ink, message) = match notice {
        UndoNotice::Reverted => (Role::Status, k.bg_soft, k.fg, "Undid the file change."),
        UndoNotice::Conflict => (
            Role::Alert,
            k.warn_soft,
            k.warn,
            "File changed since the bot wrote it. Use Undo anyway on that call to force it.",
        ),
        UndoNotice::Failed(msg) => (Role::Alert, k.warn_soft, k.danger, msg.as_str()),
    };
    col().shrink(0.0).pad_xy(0.0, SPACE_1).child(
        row()
            .key("changes-undo-status")
            .role(role)
            .label(message)
            .gap(SPACE_2)
            .align(Align::Center)
            .pad_xy(SPACE_3, SPACE_2)
            .radius(RADIUS_M)
            .fill(fill)
            .child(words(message, SIZE_UI, LEADING, ink).w(0.0).grow(1.0))
            .child(
                controls::ghost(
                    k,
                    "changes-undo-dismiss".to_owned(),
                    "Dismiss undo notice",
                    "Dismiss",
                    false,
                )
                .on_press(|app: &mut App| app.changes.undo_notice = None),
            ),
    )
}

/// `.changes`: where the list comes from and Reload, the notices, the files, and the comments.
fn changes(app: &App, k: &Tokens) -> V {
    let pages = &app.state.pages;
    let listed = pages.get(LIST);
    let failed = pages.error(LIST);
    let source = listed.map_or("", |l| l["source"].as_str().unwrap_or_default());
    let status = match (failed, listed) {
        (Some(why), _) => why,
        (None, None) => "Loading the changes…",
        (None, Some(_)) if source == "git" => {
            "From Git: what is not committed yet in the bot's folder. Files that Git ignores are not shown."
        }
        (None, Some(_)) => {
            "From the copies Bate keeps of what the bot's own write and edit replaced."
        }
    };
    let tools = row()
        .shrink(0.0)
        .pad_xy(0.0, SPACE_1)
        .gap(SPACE_2)
        .align(Align::Start)
        .child(
            words(status, SIZE_UI, LEADING, k.fg_muted)
                .key("changes-status")
                .role(Role::Status)
                .w(0.0)
                .grow(1.0),
        )
        .child(
            controls::small(k, RELOAD.to_owned(), "Reload", "Reload", false)
                .on_press(|app: &mut App| reload(app)),
        );
    let mut out = col().key("changes").grow(1.0).h(0.0).child(tools);
    if let Some(notice) = &app.changes.undo_notice {
        out = out.child(undo_status(k, notice));
    }
    if let Some(why) = failed {
        out = out.child(error(k, why));
    }
    if let Some(listed) = listed {
        if source == "copies" {
            out = out.child(banner(
                k,
                "This list may be incomplete: files that the bot changed with a command, or through an installed agent, are not in it.",
            ));
        }
        if listed["git"] != true {
            out = out.child(banner(
                k,
                "Git is not installed on this Mac. A folder under Git is not listed from Git, and a changed file cannot be compared with its earlier version.",
            ));
        }
        if files_of(app).is_empty() {
            out = out.child(col().align(Align::Center).child(
                words("No changes to show.", SIZE_UI, LEADING, k.fg_muted).pad_xy(0.0, SPACE_2),
            ));
        }
    }
    let page = &app.changes;
    let laid = Rc::new(plan(app));
    let rows = laid.iter().map(|s| 1 + s.len).sum();
    out = out.child(
        col()
            .key("changes-files")
            .grow(1.0)
            .h(0.0)
            .scroll_y()
            .child(
                list(
                    format!("changes-rows-{}-{}", page.round, page.epoch),
                    rows,
                    move |i| row_key(&laid, i),
                    |app: &App, cx: &Cx, i| slot(app, cx, i),
                )
                .estimate(|_| LEADING_SMALL),
            ),
    );
    if listed.is_some_and(|l| l["more"] == true) {
        out = out.child(note(k, "Only the first files are listed."));
    }
    if page.sent {
        out = out.child(
            note(k, "Sent to the bot.")
                .key("changes-sent")
                .role(Role::Status),
        );
    }
    if !page.comments().is_empty() {
        out = out.child(comments(app, k));
    }
    out
}

// ---- The files and their diffs: the rows of one list ----

/// What the body of an open file is.
enum Body {
    Error(String),
    Loading,
    Note(&'static str),
    Diff(Rc<Vec<Row>>),
}

fn body_of(app: &App, path: &str) -> Body {
    let key = format!("{FILES}{path}");
    let pages = &app.state.pages;
    let Some(shown) = pages.get(&key) else {
        return match pages.error(&key) {
            Some(why) => Body::Error(why.to_owned()),
            None => Body::Loading,
        };
    };
    match shown["kind"].as_str().unwrap_or_default() {
        "binary" => Body::Note("A binary file: not shown."),
        "large" => Body::Note("A large file: not shown."),
        kind => match app.changes.parsed.get(path) {
            Some(rows) if !rows.is_empty() => Body::Diff(rows.clone()),
            _ if kind == "none" => {
                Body::Note("Nothing to show: the file is as it was, or is not a plain file.")
            }
            _ => Body::Note("No lines to show."),
        },
    }
}

/// The row the comment box is under, for the lines `range` takes in, when it takes in a line.
fn compose_after(rows: &[Row], range: Range) -> Option<usize> {
    let last = rows.len().checked_sub(1)?;
    let (low, high) = (
        range.from.min(range.to).min(last),
        range.from.max(range.to).min(last),
    );
    rows[low..=high].iter().any(Row::is_line).then_some(high)
}

/// How many rows of the list an open file's body takes.
fn body_len(app: &App, path: &str) -> usize {
    match body_of(app, path) {
        Body::Diff(rows) => {
            let compose = app
                .changes
                .composing
                .get(path)
                .is_some_and(|r| compose_after(&rows, *r).is_some());
            rows.len() + usize::from(compose) + 1
        }
        _ => 1,
    }
}

/// How one file lays out in the list, enough to name its rows without the diffs.
struct Span {
    path: String,
    open: bool,
    /// How many rows its body takes.
    len: usize,
    /// Whether the body is a diff, and the row the comment box is under, if it is shown.
    diff: bool,
    compose: Option<usize>,
}

fn plan(app: &App) -> Vec<Span> {
    let files = files_of(app);
    shown_order(app)
        .into_iter()
        .map(|f| {
            let path = f["path"].as_str().unwrap_or_default().to_owned();
            let open = app.changes.is_file_open(&path, files.len());
            let (len, diff, compose) = match (open, body_of(app, &path)) {
                (false, _) => (0, false, None),
                (true, Body::Diff(rows)) => {
                    let after = app
                        .changes
                        .composing
                        .get(&path)
                        .and_then(|r| compose_after(&rows, *r));
                    (rows.len() + usize::from(after.is_some()) + 1, true, after)
                }
                (true, _) => (1, false, None),
            };
            Span {
                path,
                open,
                len,
                diff,
                compose,
            }
        })
        .collect()
}

/// The files as the list has them: the one that was asked for first, then as the service gave them.
fn shown_order(app: &App) -> Vec<&Value> {
    let focus = focused(app);
    let mut files: Vec<&Value> = files_of(app).iter().collect();
    files.sort_by_key(|f| f["path"].as_str() != focus.as_deref());
    files
}

/// What names row `i` of the list: the same for the same line of the same file wherever it is, so
/// that what was measured of it goes with it when rows come in above it.
fn row_key(plan: &[Span], i: usize) -> String {
    let mut at = i;
    for span in plan {
        if at == 0 {
            return format!("s:{}", span.path);
        }
        at -= 1;
        if !span.open {
            continue;
        }
        if at >= span.len {
            at -= span.len;
            continue;
        }
        return if !span.diff {
            format!("b:{}", span.path)
        } else if at == span.len - 1 {
            format!("e:{}", span.path)
        } else {
            match span.compose {
                Some(after) if at == after + 1 => format!("c:{}", span.path),
                Some(after) if at > after + 1 => format!("l:{}:{}", span.path, at - 1),
                _ => format!("l:{}:{at}", span.path),
            }
        };
    }
    format!("x:{i}")
}

/// What follows the body of an open file: the margin under it, which the next file's own top
/// margin takes part of (`margin: var(--space-2) 0` against `li + li`, which collapse).
fn room_after(last: bool) -> f32 {
    if last { SPACE_2 } else { SPACE_2 - SPACE_1 }
}

/// What a row of the list is.
enum Slot {
    Summary {
        first: bool,
    },
    /// A note, or why there is none, and whether the file is the last.
    Body(Body, bool),
    Line(Rc<Vec<Row>>, usize),
    Compose(Rc<Vec<Row>>, Range),
    /// The room after a diff, and whether the file is the last.
    End(bool),
}

fn slot_at(app: &App, i: usize) -> Option<(String, Slot)> {
    let files = files_of(app);
    let mut at = i;
    for (n, file) in shown_order(app).into_iter().enumerate() {
        let path = file["path"].as_str().unwrap_or_default().to_owned();
        if at == 0 {
            return Some((path, Slot::Summary { first: n == 0 }));
        }
        at -= 1;
        if !app.changes.is_file_open(&path, files.len()) {
            continue;
        }
        let len = body_len(app, &path);
        if at >= len {
            at -= len;
            continue;
        }
        let slot = match body_of(app, &path) {
            Body::Diff(rows) => {
                let range = app.changes.composing.get(&path).copied();
                let compose = range.and_then(|r| compose_after(&rows, r).map(|after| (after, r)));
                if at == len - 1 {
                    Slot::End(n + 1 == files.len())
                } else {
                    match compose {
                        Some((after, r)) if at == after + 1 => Slot::Compose(rows, r),
                        Some((after, _)) if at > after + 1 => Slot::Line(rows, at - 1),
                        _ => Slot::Line(rows, at),
                    }
                }
            }
            other => Slot::Body(other, n + 1 == files.len()),
        };
        return Some((path, slot));
    }
    None
}

/// Row `i` of the list.
fn slot(app: &App, cx: &Cx, i: usize) -> V {
    let k = Tokens::of(cx.scheme());
    let Some((path, slot)) = slot_at(app, i) else {
        return el().h(0.0);
    };
    match slot {
        Slot::Summary { first } => summary(app, &k, &path, first),
        Slot::Body(Body::Loading, last) => {
            in_place_of_diff(words("Loading…", SIZE_UI, LEADING, k.fg_muted), last)
        }
        Slot::Body(Body::Error(why), last) => in_place_of_diff(
            words(&why, SIZE_UI, LEADING, k.danger).role(Role::Alert),
            last,
        ),
        Slot::Body(Body::Note(text), last) => {
            in_place_of_diff(words(text, SIZE_UI, LEADING, k.fg_muted), last)
        }
        Slot::Body(Body::Diff(_), _) => el().h(0.0),
        Slot::Line(rows, n) => line(app, &k, &path, &rows, n),
        // A list keeps its own key on the root of a row, so the box sits inside one.
        Slot::Compose(rows, range) => col().w_full().child(compose(app, &k, &path, &rows, range)),
        Slot::End(last) => el().h(room_after(last)),
    }
}

fn status_word(status: &str) -> &str {
    match status {
        "added" => "New",
        "modified" => "Changed",
        "deleted" => "Removed",
        other => other,
    }
}

/// `.changes summary`: a file's path, what became of it, and how much, on a well; pressed it opens
/// to its diff.
fn summary(app: &App, k: &Tokens, path: &str, first: bool) -> V {
    let files = files_of(app);
    let status = files
        .iter()
        .find(|f| f["path"] == path)
        .and_then(|f| f["status"].as_str())
        .unwrap_or_default();
    let mut head = wrap_row()
        .w(0.0)
        .grow(1.0)
        .gap(SPACE_2)
        .align(Align::Center)
        .child(mono(path, SIZE_SMALL, LEADING, k.fg))
        .child(
            row()
                .shrink(0.0)
                .pad_xy(SPACE_2, 0.0)
                .radius(RADIUS_S)
                .fill(k.bg_soft_2)
                .child(
                    words(status_word(status), SIZE_SMALL, LEADING, k.fg_muted)
                        .weight(WEIGHT_STRONG),
                ),
        );
    if let Some(rows) = app.changes.parsed.get(path).filter(|r| !r.is_empty()) {
        let (added, removed) = diff::count(rows);
        head = head.child(words(
            format!("+{added} \u{2212}{removed}"),
            SIZE_SMALL,
            LEADING,
            k.fg_muted,
        ));
    }
    let comments = app
        .changes
        .comments()
        .iter()
        .filter(|c| c.path == path)
        .count();
    if comments > 0 {
        head = head.child(words(
            if comments == 1 {
                "1 comment".to_owned()
            } else {
                format!("{comments} comments")
            },
            SIZE_SMALL,
            LEADING,
            k.fg_muted,
        ));
    }
    let owned = path.to_owned();
    col()
        .pad_edges(Edges {
            top: if first { 0.0 } else { SPACE_1 },
            ..Edges::default()
        })
        .child(
            row()
                .key(format!("file-{path}"))
                .role(Role::Summary)
                .expanded(app.changes.is_file_open(path, files.len()))
                .label(path)
                .w_full()
                .min_h(ROW_H)
                .pad_xy(SPACE_3, 0.0)
                .align(Align::Center)
                .radius(RADIUS_M)
                .fill(k.bg_soft)
                .cursor(Cursor::Pointer)
                .focusable()
                .focus_ring(k.accent)
                .on_press(move |app: &mut App| toggle(app, &owned))
                .child(head),
        )
}

/// The width of the column of line numbers of a file: at least `5ch`, and the digits of the
/// largest number with the button's padding.
pub(crate) fn gutter(rows: &[Row]) -> f32 {
    let ch = MONO_ADVANCE * SIZE_SMALL;
    let digits = rows
        .iter()
        .filter_map(Row::number)
        .max()
        .map_or(1, |n| n.to_string().len()) as f32;
    (NUMBER_CH * ch).max(digits * ch + 2.0 * SPACE_2)
}

/// `.diff tr`: a line, or a hunk's header, with its number to comment on it.
fn line(app: &App, k: &Tokens, path: &str, rows: &Rc<Vec<Row>>, n: usize) -> V {
    let r = &rows[n];
    if r.kind == Kind::Hunk {
        // The list keeps its own key on the root of a row, so the header sits inside one.
        return col().w_full().child(
            row()
                .key(format!("hunk-{path}-{n}"))
                .w_full()
                .pad_xy(SPACE_2, 0.0)
                .fill(k.bg_soft)
                .child(
                    mono(&r.text, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                        .w(0.0)
                        .grow(1.0),
                ),
        );
    }
    let page = &app.changes;
    let chosen = match &page.drag {
        Some(d) if d.path == path => Some((d.from.min(d.to), d.from.max(d.to))),
        _ => page
            .composing
            .get(path)
            .map(|c| (c.from.min(c.to), c.from.max(c.to))),
    }
    .is_some_and(|(low, high)| n >= low && n <= high);
    let marked = page
        .comments()
        .iter()
        .any(|c| c.path == path && c.covers(r));
    let fill = if chosen {
        Some(k.bg_current)
    } else {
        match r.kind {
            Kind::Add => Some(k.diff_add),
            Kind::Del => Some(k.diff_del),
            _ => None,
        }
    };
    let number = r.number().unwrap_or_default();
    let label = format!(
        "Comment on {}line {number}",
        if r.kind == Kind::Del { "removed " } else { "" }
    );
    let sign = match r.kind {
        Kind::Add => "+",
        Kind::Del => "-",
        _ => " ",
    };
    let (owned, hover_path, via_number) = (path.to_owned(), path.to_owned(), path.to_owned());
    let mut cell = row()
        .key(format!("line-{path}-{n}"))
        .role(Role::Button)
        .label(label)
        .w(gutter(rows))
        .shrink(0.0)
        .pad_xy(SPACE_2, 0.0)
        .justify(weft::Justify::End)
        .focusable()
        .focus_ring(k.accent)
        .on_press_with(move |app: &mut App, act: &mut Act| {
            pick(app, act, &via_number, n, n, n);
        })
        .on_drag(move |app: &mut App, ev| {
            let page = &mut app.changes;
            match ev.phase {
                DragPhase::Start => {
                    page.drag = Some(Drag {
                        path: owned.clone(),
                        from: n,
                        to: n,
                    });
                }
                DragPhase::Move => {}
                DragPhase::End => {
                    if let Some(d) = page.drag.take()
                        && d.from != d.to
                    {
                        pick_range(app, &d.path, d.from, d.to, d.from);
                    }
                }
            }
        })
        .child(mono(
            &number.to_string(),
            SIZE_SMALL,
            LEADING_SMALL,
            k.fg_muted,
        ));
    if marked {
        // `inset 3px 0 0 warn`.
        cell = cell.shadow(Shadow::inset(3.0, 0.0, 0.0, 0.0, k.warn));
    }
    let owned = path.to_owned();
    let mut tr = row()
        .w_full()
        .cursor(Cursor::Pointer)
        .on_hover(move |app: &mut App, on| {
            if on
                && let Some(d) = &mut app.changes.drag
                && d.path == hover_path
            {
                d.to = n;
            }
        })
        .on_press_with(move |app: &mut App, act: &mut Act| {
            pick(app, act, &owned, n, n, n);
        })
        .child(cell)
        .child(
            mono(
                &format!("{sign}{}", r.text),
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg,
            )
            .w(0.0)
            .grow(1.0)
            .pad_xy(SPACE_2, 0.0),
        );
    if let Some(fill) = fill {
        tr = tr.fill(fill);
    }
    tr
}

/// The lines `from` to `to` of a file are the ones being written about.
fn pick_range(app: &mut App, path: &str, from: usize, to: usize, anchor: usize) {
    let (low, high) = (from.min(to), from.max(to));
    app.changes.composing.insert(
        path.to_owned(),
        Range {
            from: low,
            to: high,
            anchor,
        },
    );
}

fn pick(app: &mut App, act: &mut Act, path: &str, from: usize, to: usize, anchor: usize) {
    pick_range(app, path, from, to, anchor);
    act.focus(format!("{COMPOSE}{path}"));
    act.scroll_into_view(format!("compose-{path}"));
}

/// Widens `range` by one row up or down within `rows`, when that adjacent row is a line.
fn widened(rows: &[Row], range: Range, up: bool) -> Option<(usize, usize)> {
    let last = rows.len().checked_sub(1)?;
    let (low, high) = (
        range.from.min(range.to).min(last),
        range.from.max(range.to).min(last),
    );
    if up {
        let prev = low.checked_sub(1)?;
        rows.get(prev)
            .is_some_and(Row::is_line)
            .then_some((prev, high))
    } else {
        let next = high.checked_add(1).filter(|&next| next < rows.len())?;
        rows.get(next)
            .is_some_and(Row::is_line)
            .then_some((low, next))
    }
}

/// `tr.compose`: the box a comment is written in, under the lines it is about.
fn compose(app: &App, k: &Tokens, path: &str, rows: &Rc<Vec<Row>>, range: Range) -> V {
    let Some(last) = rows.len().checked_sub(1) else {
        return el().h(0.0);
    };
    let range = Range {
        from: range.from.min(range.to).min(last),
        to: range.from.max(range.to).min(last),
        anchor: range.anchor.min(last),
    };
    let key = format!("{COMPOSE}{path}");
    let typed = app.forms.value(&key, "").to_owned();
    let about = diff::comment_on(String::new(), path, rows, range.from, range.to, "");
    let place = about.as_ref().map(Comment::place).unwrap_or_default();
    let ready = !typed.trim().is_empty();
    let (owned, id) = (path.to_owned(), path.to_owned());
    let field = {
        let typed_key = key.clone();
        text_area(key.clone())
            .label(format!("Comment on {place}"))
            .value(&typed)
            .min_rows(2)
            .max_rows(2)
            .resizable(CONTROL_H, forms::RESIZE_MAX_H)
            .on_change(move |app: &mut App, _, new| app.forms.set(&typed_key, new))
            .radius(RADIUS_M)
            .fill(k.bg_field)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(k.fg)
            .pad_xy(SPACE_3, SPACE_2)
            .focus_ring(k.accent)
    };
    let above = range
        .from
        .checked_sub(1)
        .and_then(|i| rows.get(i))
        .is_some_and(Row::is_line);
    let below = range
        .to
        .checked_add(1)
        .and_then(|i| rows.get(i))
        .is_some_and(Row::is_line);
    let add = {
        let (fill, ink) = if ready {
            (k.ink, k.on_ink)
        } else {
            (k.bg_soft, k.fg_muted)
        };
        let b = controls::button(k, format!("comment-add-{id}"), "Add comment", !ready)
            .h(CONTROL_H)
            .pad_xy(SPACE_3, 0.0)
            .fill(fill)
            .opacity(1.0)
            .child(words("Add comment", SIZE_UI, LEADING, ink).weight(500));
        if ready {
            let add_path = owned.clone();
            b.hover_fill(k.ink.mix(k.bg, 0.16))
                .on_press(move |app: &mut App| add_comment(app, &add_path))
        } else {
            b
        }
    };
    let cancel = {
        let cancel_path = owned.clone();
        controls::button(k, format!("comment-cancel-{id}"), "Cancel", false)
            .h(CONTROL_H)
            .pad_xy(SPACE_3, 0.0)
            .fill(k.bg_soft)
            .hover_fill(k.bg_soft_2)
            .child(words("Cancel", SIZE_UI, LEADING, k.fg).weight(500))
            .on_press(move |app: &mut App| end_compose(app, &cancel_path))
    };
    let widen = |label: &'static str, key: String, enabled: bool, up: bool| {
        let path = owned.clone();
        let b = controls::small(k, key, label, label, !enabled);
        if enabled {
            b.on_press_with(move |app: &mut App, act: &mut Act| {
                let next = app.changes.parsed.get(&path).and_then(|rows| {
                    let r = app.changes.composing.get(&path).copied().unwrap_or(range);
                    widened(rows, r, up).map(|(from, to)| (from, to, r.anchor))
                });
                if let Some((from, to, anchor)) = next {
                    pick(app, act, &path, from, to, anchor);
                }
            })
        } else {
            b
        }
    };
    col()
        .key(format!("compose-{path}"))
        .w_full()
        .pad(SPACE_2)
        .fill(k.bg_soft)
        .child(
            col()
                .gap(SPACE_1)
                .child(words(format!("Comment on {place}"), SIZE_UI, LEADING, k.fg))
                .child(field),
        )
        .child(
            wrap_row()
                .pad_edges(Edges {
                    top: SPACE_2,
                    ..Edges::default()
                })
                .gap(SPACE_2)
                .line_gap(SPACE_2)
                .align(Align::Center)
                .child(add)
                .child(cancel)
                .child(widen(
                    "Line above",
                    format!("comment-above-{id}"),
                    above,
                    true,
                ))
                .child(widen(
                    "Line below",
                    format!("comment-below-{id}"),
                    below,
                    false,
                )),
        )
}

fn end_compose(app: &mut App, path: &str) {
    app.changes.composing.remove(path);
    app.forms.forget(&format!("{COMPOSE}{path}"));
}

/// Add comment: what is written is kept, and the box closes; nothing written adds none.
fn add_comment(app: &mut App, path: &str) {
    let key = format!("{COMPOSE}{path}");
    let text = app.forms.value(&key, "").trim().to_owned();
    let range = app.changes.composing.get(path).copied();
    let rows = app.changes.parsed.get(path).cloned();
    if let (false, Some(range), Some(rows)) = (text.is_empty(), range, rows) {
        app.changes.made += 1;
        let id = format!("c{}-{}", app.now, app.changes.made);
        if let Some(made) = diff::comment_on(id, path, &rows, range.from, range.to, &text) {
            let mut kept = app.changes.comments().to_vec();
            kept.push(made);
            app.changes.keep(kept);
        }
    }
    end_compose(app, path);
}

// ---- The comments, at the foot ----

/// `section.comments`: the kept comments, always in reach, with the button that sends them.
fn comments(app: &App, k: &Tokens) -> V {
    let page = &app.changes;
    let kept = page.comments();
    let n = kept.len();
    let open = app.forms.is_open("changes:comments");
    let mut section = col()
        .key("changes-comments")
        .role(Role::Group)
        .label("Comments")
        .shrink(0.0)
        .pad_edges(Edges {
            top: SPACE_2,
            ..Edges::default()
        })
        .child({
            let said = if n == 1 {
                "1 comment".to_owned()
            } else {
                format!("{n} comments")
            };
            let summary = row()
                .label(said.clone())
                .w_full()
                .min_h(ROW_H)
                .pad_xy(SPACE_3, 0.0)
                .align(Align::Center)
                .radius(RADIUS_M)
                .fill(k.bg_soft)
                .cursor(Cursor::Pointer)
                .focus_ring(k.accent)
                .child(words(said, SIZE_UI, LEADING, k.fg));
            let mut rows = col()
                .key("changes-comment-rows")
                .gap(SPACE_1)
                .max_h(ROW_H * COMMENT_ROWS)
                .scroll_y();
            if open {
                for c in kept {
                    rows = rows.child(comment_row(k, c));
                }
            }
            weft::disclosure_with(
                "changes-comments-list",
                summary,
                open,
                |app: &mut App, to| app.forms.set_open("changes:comments", to),
                // `.rows` has `margin: var(--space-2) 0`.
                col().pad_xy(0.0, SPACE_2).child(rows),
            )
        });
    if let Some(why) = &page.failed {
        section = section.child(error(k, why));
    }
    let send = controls::button(
        k,
        "changes-send".to_owned(),
        "Send comments to the bot",
        page.sending,
    )
    .h(CONTROL_H)
    .pad_xy(SPACE_3, 0.0)
    .fill(k.ink)
    .child(words("Send comments to the bot", SIZE_UI, LEADING, k.on_ink).weight(500));
    let discard = controls::button(k, "changes-discard".to_owned(), "Discard", page.sending)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .fill(k.bg_soft)
        .child(words("Discard", SIZE_UI, LEADING, k.fg).weight(500));
    let (send, discard) = if page.sending {
        (send, discard)
    } else {
        (
            send.hover_fill(k.ink.mix(k.bg, 0.16))
                .on_press(|app: &mut App| send_comments(app)),
            discard
                .hover_fill(k.bg_soft_2)
                .on_press(|app: &mut App| app.changes.keep(Vec::new())),
        )
    };
    section.child(
        wrap_row()
            .gap(SPACE_2)
            .line_gap(SPACE_2)
            .align(Align::Center)
            .child(send)
            .child(discard),
    )
}

/// `.rows li`: a comment with its file and lines, and Remove.
fn comment_row(k: &Tokens, c: &Comment) -> V {
    let id = c.id.clone();
    row()
        .key(format!("comment-{}", c.id))
        .min_h(ROW_H_L)
        .shrink(0.0)
        .pad_xy(SPACE_4, SPACE_2)
        .gap(SPACE_3)
        .align(Align::Center)
        .radius(RADIUS_M)
        .fill(k.bg_soft)
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .child(words(&c.path, SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG))
                .child(words(c.place(), SIZE_SMALL, LEADING_SMALL, k.fg_muted))
                .child(words(&c.text, SIZE_SMALL, LEADING_SMALL, k.fg_muted)),
        )
        .child(
            forms::action(
                k,
                format!("comment-remove-{}", c.id),
                "Remove",
                forms::Kind::Fill,
                true,
                true,
            )
            .label(format!("Remove the comment on {}, {}", c.path, c.place()))
            .on_press(move |app: &mut App| {
                let kept = app
                    .changes
                    .comments()
                    .iter()
                    .filter(|c| c.id != id)
                    .cloned()
                    .collect();
                app.changes.keep(kept);
            }),
        )
}

/// Send comments to the bot: one message in the conversation, which is gone from here once it is
/// in.
fn send_comments(app: &mut App) {
    let Some(subject) = app.changes.open.clone() else {
        return;
    };
    let message = diff::message(app.changes.comments());
    let mut fields = subject.fields();
    fields["nonce"] = json!(app.nonce());
    fields["text"] = json!(message);
    app.changes.sending = true;
    app.changes.sent = false;
    app.changes.failed = None;
    app.run(SEND, "prompt", fields, &[]);
}

// ---- In the conversation ----

/// `Run`'s quiet line under a run that wrote files: how many, See changes, and (when the turn has
/// undoable file copies) Undo turn. None while the bot works.
pub fn changed(
    app: &App,
    id: i64,
    turn_id: Option<&str>,
    parts: &[chat::Part],
    k: &Tokens,
) -> Option<V> {
    if app.working() {
        return None;
    }
    let files = chat::changed_files(parts).len();
    if files == 0 {
        return None;
    }
    let mut r = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(words(
            if files == 1 {
                "Changed 1 file".to_owned()
            } else {
                format!("Changed {files} files")
            },
            SIZE_UI,
            LEADING,
            k.fg_muted,
        ))
        .child(
            controls::ghost(
                k,
                format!("see-changes-{id}"),
                "See changes",
                "See changes",
                false,
            )
            .on_press(|app: &mut App| show(app)),
        );
    if let Some(turn) = turn_id.filter(|_| chat::has_undoable_changes(parts)) {
        let owned = turn.to_owned();
        r = r.child(
            controls::ghost(
                k,
                format!("turn-undo-{id}"),
                "Undo turn",
                "Undo turn",
                app.changes.turn_undo_pending.is_some(),
            )
            .tip("Preview and undo all file edits from this turn")
            .on_press(move |app: &mut App| preview_turn_undo(app, &owned)),
        );
    }
    Some(r)
}

/// Requests a pre-flight `preview_undo_turn` for `turn_id` and opens the confirmation drawer.
pub fn preview_turn_undo(app: &mut App, turn_id: &str) {
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    app.changes.turn_undo_id = Some(turn_id.to_owned());
    app.changes.turn_undo_preview = None;
    app.changes.turn_undo_loading = true;
    app.changes.turn_undo_error = None;
    app.changes.turn_undo_notice = None;
    app.changes.turn_undo_preview_replies = app.state.pages.replies(TURN_PREVIEW_KEY);
    app.read_now(
        TURN_PREVIEW_KEY,
        "preview_undo_turn",
        json!({"bot": bot, "turnId": turn_id}),
    );
}

/// Confirms batch restoration for `turn_id` via `undo_turn`.
pub fn run_turn_undo(app: &mut App, turn_id: &str, force: bool) {
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    app.changes.turn_undo_pending = Some(turn_id.to_owned());
    app.changes.turn_undo_error = None;
    let mut fields = json!({"bot": bot, "turnId": turn_id});
    if force {
        fields["force"] = json!(true);
    }
    app.run(TURN_UNDO_KEY, "undo_turn", fields, &[]);
}

/// Dismisses the turn-undo preview card.
pub fn cancel_turn_undo(app: &mut App) {
    app.changes.turn_undo_id = None;
    app.changes.turn_undo_preview = None;
    app.changes.turn_undo_loading = false;
    app.changes.turn_undo_error = None;
}

/// Renders the inline turn-undo confirmation card or completion notice above the composer.
pub fn turn_undo_panel(app: &App, k: &Tokens) -> Option<V> {
    if let Some(turn_id) = &app.changes.turn_undo_id {
        let busy = app.changes.turn_undo_pending.is_some();
        let mut card = col()
            .key("turn-undo-panel")
            .role(Role::Group)
            .label("Undo turn changes")
            .gap(SPACE_2)
            .pad_xy(SPACE_4, SPACE_3)
            .radius(RADIUS_L)
            .fill(k.bg_soft)
            .child(words("Undo turn changes", SIZE_UI, LEADING, k.fg).weight(WEIGHT_STRONG));
        if app.changes.turn_undo_loading {
            card = card.child(words(
                "Checking affected files…",
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg_muted,
            ));
        } else if let Some(preview) = &app.changes.turn_undo_preview {
            let mut list = col()
                .key("turn-undo-files")
                .gap(SPACE_1)
                .pad_xy(SPACE_2, SPACE_2)
                .radius(RADIUS_M)
                .fill(k.bg_soft);
            for file in &preview.files {
                let action_word = if file.action == "delete" {
                    "Delete"
                } else {
                    "Restore"
                };
                let mut frow = row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(
                        mono(&file.path, SIZE_SMALL, LEADING_SMALL, k.fg)
                            .w(0.0)
                            .grow(1.0),
                    )
                    .child(words(action_word, SIZE_SMALL, LEADING_SMALL, k.fg_muted).shrink(0.0));
                if file.conflict {
                    let why = file.reason.as_deref().unwrap_or("Changed since turn");
                    frow = frow.child(words(why, SIZE_SMALL, LEADING_SMALL, k.danger).shrink(0.0));
                }
                list = list.child(frow);
            }
            card = card.child(list);
            if !preview.can_undo {
                card = card.child(
                    words(
                        "One or more files changed after this turn. Undo anyway to overwrite them.",
                        SIZE_SMALL,
                        LEADING_SMALL,
                        k.warn,
                    )
                    .role(Role::Alert),
                );
            }
            let tid = turn_id.clone();
            let count = preview.files.len();
            let noun = if count == 1 { "file" } else { "files" };
            let confirm = if preview.can_undo {
                forms::action(
                    k,
                    "turn-undo-confirm",
                    &format!("Undo {count} {noun}"),
                    forms::Kind::Primary,
                    true,
                    !busy,
                )
                .on_press(move |app: &mut App| run_turn_undo(app, &tid, false))
            } else {
                forms::action(
                    k,
                    "turn-undo-force",
                    "Undo anyway",
                    forms::Kind::Danger,
                    true,
                    !busy,
                )
                .on_press(move |app: &mut App| run_turn_undo(app, &tid, true))
            };
            card = card.child(
                row().gap(SPACE_2).child(confirm).child(
                    controls::small(k, "turn-undo-cancel".to_owned(), "Cancel", "Cancel", busy)
                        .on_press(|app: &mut App| cancel_turn_undo(app)),
                ),
            );
        }
        if let Some(err) = &app.changes.turn_undo_error {
            card = card.child(
                words(err.clone(), SIZE_SMALL, LEADING_SMALL, k.danger)
                    .key("turn-undo-error")
                    .role(Role::Alert),
            );
            if app.changes.turn_undo_preview.is_none() {
                card = card.child(
                    controls::small(k, "turn-undo-cancel".to_owned(), "Close", "Close", false)
                        .on_press(|app: &mut App| cancel_turn_undo(app)),
                );
            }
        }
        return Some(card);
    }
    if let Some(notice) = &app.changes.turn_undo_notice {
        return Some(
            row()
                .key("turn-undo-notice")
                .role(Role::Status)
                .gap(SPACE_2)
                .align(Align::Center)
                .pad_xy(SPACE_4, SPACE_2)
                .radius(RADIUS_M)
                .fill(k.bg_soft)
                .child(
                    words(notice.clone(), SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                        .w(0.0)
                        .grow(1.0),
                )
                .child(
                    controls::ghost(
                        k,
                        "turn-undo-notice-dismiss".to_owned(),
                        "Dismiss",
                        "Dismiss",
                        false,
                    )
                    .on_press(|app: &mut App| app.changes.turn_undo_notice = None),
                ),
        );
    }
    None
}

/// `.undo`: at the end of the row of a call that kept the earlier file, Undo; once used, "Undone";
/// when the file is no longer as the call left it, why, and Undo anyway.
pub fn undo(app: &App, call: &Call, k: &Tokens) -> Option<V> {
    let change = call
        .undo
        .as_deref()
        .filter(|_| call.is_error != Some(true))?;
    let id = call.id;
    if call.undone {
        return Some(
            words("Undone", SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                .key(format!("undone-{id}"))
                .role(Role::Status),
        );
    }
    let key = format!("undo:{change}");
    let saves = &app.state.pages.saves;
    let busy = saves.busy(&key);
    let failure = saves.failure(&key);
    let changed = failure.is_some_and(|f| f.code == "changed");
    let mut line = wrap_row().gap(SPACE_2).align(Align::Center);
    if changed {
        line = line.child(
            words(
                "No longer as the bot left it.",
                SIZE_SMALL,
                LEADING_SMALL,
                k.danger,
            )
            .key(format!("undo-changed-{id}"))
            .role(Role::Alert),
        );
    } else if let Some(failure) = failure {
        line = line.child(
            words(&failure.message, SIZE_SMALL, LEADING_SMALL, k.danger)
                .key(format!("undo-error-{id}"))
                .role(Role::Alert),
        );
    }
    let owned = change.to_owned();
    Some(if changed {
        line.child(
            forms::action(
                k,
                format!("undo-anyway-{id}"),
                "Undo anyway",
                forms::Kind::Danger,
                true,
                !busy,
            )
            .on_press(move |app: &mut App| undo_now(app, &owned, true)),
        )
    } else {
        line.child(
            controls::small(k, format!("undo-{id}"), "Undo", "Undo", busy)
                .on_press(move |app: &mut App| undo_now(app, &owned, false)),
        )
    })
}

fn undo_now(app: &mut App, change: &str, force: bool) {
    let Some(bot) = app.state.open.as_ref().map(|o| o.bot.clone()) else {
        return;
    };
    app.changes.undo_pending = Some(change.to_owned());
    app.changes.undo_notice = None;
    app.run(
        &format!("undo:{change}"),
        "undo_change",
        json!({"bot": bot, "change": change, "force": force}),
        &[],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pane_sits_beside_the_conversation_until_it_would_leave_it_too_little() {
        // 1180 - 280 - 340 = 560 of room: the wanted width fits.
        assert_eq!(placed(480.0, 1180.0), (480.0, false));
        // Wanted wider than the room leaves the conversation its least.
        assert_eq!(placed(900.0, 1180.0), (560.0, false));
        // Wanted narrower than the least is the least.
        assert_eq!(placed(10.0, 1180.0), (MIN_PANE, false));
        // 859 leaves 239 of room: a sheet over the conversation, at most 90% of the window.
        assert_eq!(placed(480.0, 859.0), (480.0, true));
        assert_eq!(placed(2000.0, 700.0), (630.0, true));
        // 860 is the first width with room for it.
        assert_eq!(placed(480.0, 860.0), (240.0, false));
    }

    #[test]
    fn a_title_that_is_cut_keeps_its_end() {
        assert_eq!(
            cut_middle("Changes: Maple", 14),
            (String::new(), "Changes: Maple".to_owned())
        );
        assert_eq!(
            cut_middle("abcdefghij", 4),
            ("abcdef".to_owned(), "ghij".to_owned())
        );
    }

    #[test]
    fn widened_guards_underflow_hunk_headers_and_end_of_diff() {
        let rows = diff::parse("@@ -1,2 +1,2 @@\n-old\n+new\n");
        assert_eq!(
            widened(
                &[],
                Range {
                    from: 0,
                    to: 0,
                    anchor: 0
                },
                true
            ),
            None
        );
        assert_eq!(
            widened(
                &rows,
                Range {
                    from: 0,
                    to: 0,
                    anchor: 0
                },
                true
            ),
            None
        );
        assert_eq!(
            widened(
                &rows,
                Range {
                    from: 1,
                    to: 1,
                    anchor: 1
                },
                true
            ),
            None
        );
        assert_eq!(
            widened(
                &rows,
                Range {
                    from: 2,
                    to: 2,
                    anchor: 2
                },
                true
            ),
            Some((1, 2))
        );
        assert_eq!(
            widened(
                &rows,
                Range {
                    from: 1,
                    to: 1,
                    anchor: 1
                },
                false
            ),
            Some((1, 2))
        );
        assert_eq!(
            widened(
                &rows,
                Range {
                    from: 1,
                    to: 2,
                    anchor: 1
                },
                false
            ),
            None
        );
        assert_eq!(
            widened(
                &rows,
                Range {
                    from: 10,
                    to: 20,
                    anchor: 10
                },
                false
            ),
            None
        );
    }

    #[test]
    fn compose_clamps_out_of_bounds_ranges_and_handles_empty_diffs_without_panicking() {
        let app = App::new(
            crate::bridge::Bridge::start(PathBuf::new()),
            crate::zone::Zone::Fixed(0),
            Some(0),
            None,
        );
        let k = Tokens::of(weft::Scheme::Light);
        let empty = Rc::new(Vec::new());
        let _ = compose(
            &app,
            &k,
            "a.rs",
            &empty,
            Range {
                from: 5,
                to: 10,
                anchor: 5,
            },
        );
        let rows = Rc::new(diff::parse("@@ -1,1 +1,1 @@\n+only\n"));
        let _ = compose(
            &app,
            &k,
            "a.rs",
            &rows,
            Range {
                from: 99,
                to: 120,
                anchor: 99,
            },
        );
        let _ = compose(
            &app,
            &k,
            "a.rs",
            &rows,
            Range {
                from: 5,
                to: 1,
                anchor: 5,
            },
        );
        app.bridge().stop();
    }

    #[test]
    fn after_prunes_composing_and_draft_text_when_a_diff_changes_or_disappears() {
        let mut app = App::new(
            crate::bridge::Bridge::start(PathBuf::new()),
            crate::zone::Zone::Fixed(0),
            Some(0),
            None,
        );
        app.changes.open = Some(Subject {
            bot: "b1".into(),
            conversation: Some("c1".into()),
        });
        app.changes.asked.insert("a.rs".into());
        app.changes.asked.insert("b.rs".into());
        app.state.pages.asked(LIST, 1);
        assert!(app.state.pages.take(
            LIST,
            1,
            Ok(json!({"files": [
                {"path": "a.rs", "status": "modified"},
                {"path": "b.rs", "status": "modified"}
            ]})),
        ));
        app.state.pages.asked("changes:file:a.rs", 2);
        assert!(app.state.pages.take(
            "changes:file:a.rs",
            2,
            Ok(json!({"kind": "text", "diff": "@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n"})),
        ));
        app.state.pages.asked("changes:file:b.rs", 3);
        assert!(app.state.pages.take(
            "changes:file:b.rs",
            3,
            Ok(json!({"kind": "text", "diff": "@@ -1,1 +1,1 @@\n+keep\n"})),
        ));
        after(&mut app);

        app.changes.composing.insert(
            "a.rs".into(),
            Range {
                from: 3,
                to: 4,
                anchor: 3,
            },
        );
        app.forms.set("changes:compose:a.rs", "draft a");
        app.changes.composing.insert(
            "b.rs".into(),
            Range {
                from: 1,
                to: 1,
                anchor: 1,
            },
        );
        app.forms.set("changes:compose:b.rs", "draft b");

        // Shrinking a.rs drops its composing state and draft, while leaving unchanged b.rs alone.
        app.state.pages.asked("changes:file:a.rs", 4);
        assert!(app.state.pages.take(
            "changes:file:a.rs",
            4,
            Ok(json!({"kind": "text", "diff": "@@ -1,1 +1,1 @@\n+x\n"})),
        ));
        after(&mut app);
        assert!(!app.changes.composing.contains_key("a.rs"));
        assert_eq!(app.forms.typed("changes:compose:a.rs"), None);
        assert_eq!(
            app.changes.composing.get("b.rs"),
            Some(&Range {
                from: 1,
                to: 1,
                anchor: 1
            })
        );
        assert_eq!(app.forms.typed("changes:compose:b.rs"), Some("draft b"));

        // Removing b.rs from the list drops its composing state and draft as well.
        app.state.pages.asked(LIST, 5);
        assert!(app.state.pages.take(
            LIST,
            5,
            Ok(json!({"files": [{"path": "a.rs", "status": "modified"}]})),
        ));
        after(&mut app);
        assert!(!app.changes.composing.contains_key("b.rs"));
        assert_eq!(app.forms.typed("changes:compose:b.rs"), None);

        app.bridge().stop();
    }
}
