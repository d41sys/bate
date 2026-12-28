//! What a bot shows or a program offers, in a pane beside the conversation: a bot's file, or one
//! of a project's surfaces (`Pane.tsx`, `pane.ts`). Only one pane is open at a time, this one or
//! the changes' (`changes.rs`), which it shares its keys, its width rules and its look with.
//!
//! A file is read off the bot's folder (or its project's) by the window itself, by strict path
//! rules: a bot's name made of letters and
//! digits, no part of the path starting with a dot, and never out of the folder. What it shows
//! is the file's text (a page, as `html` or `svg`, is its source, as text); a PNG or a JPEG is
//! drawn, whole, in the middle of the pane; a document cannot be drawn here and says so.
//!
//! The window tells the service which project's surfaces it shows and which surface it has open
//! (`watch_surfaces`), so that it hears of their changes and of no others.

use crate::app::App;
use crate::changes::{CLOSE, GRIP, PANE, PANE_W, SCRIM, cut_middle, placed};
use crate::controls::{self, Tip, mono, words};
use crate::resource::Resource;
use crate::surfaces;
use crate::tokens::*;
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use weft::{
    Align, Cursor, Cx, DragPhase, Edges, El, Placement, Rect, Role, Scheme, Side, col, el, list,
    row,
};

type V = El<App>;

/// How far the arrow keys move the pane's edge, in px.
const GRIP_STEP: f32 = 24.0;
/// The characters of a title that stay when it is cut (`cutMiddle`).
const TITLE_END: usize = 14;
/// A file is served up to this size.
const MAX_BYTES: u64 = 50 << 20;
/// How much of a file's text is shown.
const TEXT_BYTES: u64 = 2 << 20;
/// What the window asks the service about the surfaces it shows.
const WATCH: &str = "pane:watch";

/// What the pane shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    File {
        bot: String,
        path: String,
    },
    Surface {
        project: String,
        uri: String,
        name: String,
    },
}

/// A file as the pane has it.
enum Content {
    Text(Rc<Vec<String>>),
    /// A picture, drawn from its file (decoded off the window's thread).
    Image(PathBuf),
    Note(String),
}

#[derive(Default)]
pub struct Page {
    pub open: Option<Shown>,
    /// The width the person dragged the pane to.
    want: Option<f32>,
    /// The width the pane had when a drag of its grip began.
    grip: Option<f32>,
    /// Where the bots' folders are: the service's home, unless a test says another.
    home: Option<PathBuf>,
    content: Option<Content>,
    /// The surface that is open: where it is read from, what is chosen.
    pub view: surfaces::View,
    /// What `watch_surfaces` was last given; none while it is the start's, no project.
    watching: Option<Value>,
}

impl Page {
    /// Where the bots' folders are, as a window on another home has it.
    pub fn keep_home(&mut self, home: PathBuf) {
        self.home = Some(home);
    }

    fn home(&self) -> PathBuf {
        self.home.clone().unwrap_or_else(proto::paths::home)
    }
}

// ---- What `pane.ts` and `Markdown.ts` work out ----

fn has_scheme(s: &str) -> bool {
    s.split_once(':').is_some_and(|(scheme, _)| {
        scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    })
}

/// A file in the bot's folder, by a relative path that stays inside it; none otherwise.
pub fn in_folder(href: &str) -> Option<String> {
    if href.is_empty()
        || has_scheme(href)
        || href.starts_with(['/', '#', '?', '\\'])
        || href.contains('\0')
    {
        return None;
    }
    let raw = href.split(['?', '#']).next().unwrap_or_default();
    let path = decode(raw)?;
    if path.is_empty()
        || has_scheme(&path)
        || path.starts_with(['/', '#', '?', '\\'])
        || path.contains(['\\', '\0'])
    {
        return None;
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    (!parts.is_empty() && !parts.iter().any(|p| p.starts_with('.'))).then(|| parts.join("/"))
}

/// `decodeURIComponent`: none for a `%` that is not two hex digits, or for bytes that are not text.
fn decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The file `path` names for `bot`, if it is inside the folder of its project, or inside the bot's
/// own folder, once links are followed.
pub fn locate(home: &Path, bot: &str, path: &str) -> Option<PathBuf> {
    if bot.is_empty() || !bot.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    // Hidden files (the engine's own, such as its sessions) are not shown.
    if parts.is_empty() || parts.iter().any(|p| p.starts_with('.')) {
        return None;
    }
    // A bot in a project works in the project's folder, so that is looked in first. Its
    // attachments stay in its own folder and cannot be shadowed by a project file.
    let own = home.join("bots").join(bot);
    let work = home.join(proto::paths::WORK).join(bot);
    let dirs = if parts[0] == "attachments" {
        [own, work]
    } else {
        [work, own]
    };
    dirs.into_iter().find_map(|dir| {
        let dir = dir.canonicalize().ok()?;
        let file = dir.join(parts.join("/")).canonicalize().ok()?;
        file.starts_with(&dir).then_some(file)
    })
}

/// Whether a file is shown as the text it is.
fn is_text(file: &Path) -> bool {
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "txt" | "md" | "csv" | "log" | "json" | "css" | "js" | "mjs" | "html" | "htm" | "svg" | ""
    )
}

/// Whether a file is a picture the window draws.
fn is_picture(file: &Path) -> bool {
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")
}

fn read_file(home: &Path, bot: &str, path: &str) -> Content {
    let Some(file) = locate(home, bot, path) else {
        return Content::Note("That file is not here.".to_owned());
    };
    let name = file
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    match std::fs::metadata(&file) {
        Ok(m) if m.is_file() && m.len() <= MAX_BYTES => {}
        Ok(m) if m.is_file() => return Content::Note(format!("{name} is too large to show.")),
        _ => return Content::Note("That file is not here.".to_owned()),
    }
    if is_picture(&file) {
        return Content::Image(file);
    }
    if !is_text(&file) {
        return Content::Note(format!("{name} cannot be shown in this window."));
    }
    let mut bytes = Vec::new();
    let read = std::fs::File::open(&file).and_then(|f| f.take(TEXT_BYTES).read_to_end(&mut bytes));
    if read.is_err() {
        return Content::Note("That file is not here.".to_owned());
    }
    let mut lines: Vec<String> = String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::to_owned)
        .collect();
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > TEXT_BYTES) {
        lines.push("The rest of the file is not shown.".to_owned());
    }
    Content::Text(Rc::new(lines))
}

// ---- Opening, closing ----

/// A bot's file is shown in the pane.
pub fn show_file(app: &mut App, bot: &str, path: &str) {
    crate::changes::close(app);
    let home = app.projects.pane.home();
    let content = read_file(&home, bot, path);
    let page = &mut app.projects.pane;
    page.content = Some(content);
    page.open = Some(Shown::File {
        bot: bot.to_owned(),
        path: path.to_owned(),
    });
    app.state.unwatch("pane:surface");
    sync(app);
}

/// A surface of a project is shown in the pane.
pub fn show_surface(app: &mut App, project: &str, uri: &str, name: &str) {
    crate::changes::close(app);
    let page = &mut app.projects.pane;
    page.content = None;
    page.open = Some(Shown::Surface {
        project: project.to_owned(),
        uri: uri.to_owned(),
        name: name.to_owned(),
    });
    surfaces::open(app, project, uri);
    sync(app);
}

/// The pane is closed: what it asked for is forgotten.
pub fn close(app: &mut App) {
    if app.projects.pane.open.is_none() {
        return;
    }
    app.state.unwatch("pane:surface");
    app.forms.forget_prefix("pane:");
    let page = &mut app.projects.pane;
    page.open = None;
    page.content = None;
    page.grip = None;
    page.view = surfaces::View::default();
    sync(app);
}

/// Escape closes the pane before it does anything else. True when it was open.
pub fn escape(app: &mut App) -> bool {
    if app.projects.pane.open.is_none() {
        return false;
    }
    close(app);
    true
}

/// The window says which project's surfaces it shows and which surface it has open, when that
/// changed: a project's page or a surface in the pane, and none otherwise.
pub fn sync(app: &mut App) {
    let (project, uri) = match &app.projects.pane.open {
        Some(Shown::Surface { project, uri, .. }) => (Some(project.clone()), Some(uri.clone())),
        _ => (
            app.screen
                .of_project()
                .then(|| app.project.clone())
                .flatten(),
            None,
        ),
    };
    let mut fields = json!({"projectId": project});
    if let Some(uri) = uri {
        fields["uri"] = json!(uri);
    }
    let was = app
        .projects
        .pane
        .watching
        .clone()
        .unwrap_or_else(|| json!({"projectId": null}));
    if was == fields {
        return;
    }
    app.projects.pane.watching = Some(fields.clone());
    app.watch(Resource::new(WATCH, "watch_surfaces", fields, &[]));
}

/// Once the service has said something: a surface that shrank is read from its last part, and
/// what the window watches follows the screen.
pub fn after(app: &mut App) {
    surfaces::follow(app);
    sync(app);
}

// ---- The look ----

/// What the pane beside the sheet takes of the row: its width and the gap before it; nothing when
/// it floats or is shut. The conversation's column has that much less.
pub fn taken(app: &App, cx: &Cx) -> f32 {
    let page = &app.projects.pane;
    if page.open.is_none() {
        return 0.0;
    }
    let (width, overlay) = placed(page.want.unwrap_or(PANE_W), cx.size().0);
    if overlay { 0.0 } else { width + SPACE_2 }
}

fn frame(app: &App, cx: &Cx) -> Option<(f32, bool)> {
    let page = &app.projects.pane;
    page.open.as_ref()?;
    Some(placed(page.want.unwrap_or(PANE_W), cx.size().0))
}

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
            .child(grip(k, width))
            .child(aside(app, cx, k, width, false)),
    )
}

/// The pane over the conversation, in a window too narrow to have it beside: an overlay against
/// the window's right edge, over the scrim that dims the rest.
pub fn overlay(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some((width, true)) = frame(app, cx) else {
        return Vec::new();
    };
    let (window_w, window_h) = cx.size();
    let scrim = el()
        .key(SCRIM)
        .role(Role::Button)
        .label("Close the pane")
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
        .modal()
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
                .child(grip(k, width))
                .child(aside(app, cx, k, width, true)),
        );
    vec![scrim, sheet]
}

/// `.pane .grip`: the strip before the pane, which resizes the pane when dragged (and by the
/// arrow keys).
fn grip(k: &Tokens, width: f32) -> V {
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
            let page = &mut app.projects.pane;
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
                app.projects.pane.want = Some(width + GRIP_STEP);
                true
            }
            "ArrowRight" => {
                app.projects.pane.want = Some(width - GRIP_STEP);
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

/// `aside.pane`: a sheet with its head, and what is shown under it.
fn aside(app: &App, cx: &Cx, k: &Tokens, width: f32, overlay: bool) -> V {
    let (label, title) = match &app.projects.pane.open {
        Some(Shown::File { path, .. }) => ("Shown file", path.clone()),
        Some(Shown::Surface { name, .. }) => ("Surface", name.clone()),
        None => ("", String::new()),
    };
    let (start, end) = cut_middle(&title, TITLE_END);
    let mut name = row().w(0.0).grow(1.0).align(Align::Center);
    if !start.is_empty() {
        name = name.child(
            words(start, SIZE_UI, LEADING, k.fg)
                .weight(WEIGHT_STRONG)
                .max_lines(1)
                .shrink(1.0),
        );
    }
    name = name.child(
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
        .child(name.role(Role::Heading).label(title.clone()).tip(title))
        .child(
            controls::close(k, CLOSE, "Close")
                .tip("Close (Esc)")
                .on_press(|app: &mut App| close(app)),
        );
    let inner = match &app.projects.pane.open {
        Some(Shown::Surface { .. }) => surfaces::view(cx, app, k),
        _ => file(app, cx, k),
    };
    col()
        .key(PANE)
        .role(Role::Group)
        .label(label)
        .w(width)
        .shrink(0.0)
        // The page's own tone, which the fills in it are made for.
        .fill(k.bg)
        .pad_edges(Edges {
            top: 0.0,
            right: SPACE_3,
            bottom: SPACE_3,
            left: SPACE_3,
        })
        // Beside the page one line parts the two; over it the dim does.
        .children((!overlay).then(|| edge(k)))
        .children(under_buttons(cx, width))
        .child(head)
        .child(inner)
}

/// Room for the window's own buttons over a pane so wide that it reaches under them.
pub(crate) fn under_buttons(cx: &Cx, width: f32) -> Option<V> {
    let inset = cx.titlebar_inset();
    (inset.height > 0.0 && cx.size().0 - width < inset.leading)
        .then(|| el().key("pane-bar").titlebar().h(WINDOW_BAR_H).shrink(0.0))
}

/// The line between the page and what stands beside it.
pub(crate) fn edge(k: &Tokens) -> V {
    el().absolute()
        .left(0.0)
        .top(0.0)
        .bottom(0.0)
        .w(1.0)
        .fill(k.border)
}

/// A file is a page of its own: white under it, whatever the window's colours.
fn file(app: &App, _cx: &Cx, k: &Tokens) -> V {
    let ink = Tokens::of(Scheme::Light).fg;
    let page = col()
        .key("file")
        .grow(1.0)
        .h(0.0)
        .radius(RADIUS_M)
        .fill(k.page);
    match &app.projects.pane.content {
        Some(Content::Text(lines)) => {
            let n = lines.len();
            page.child(
                col().key("file-text").grow(1.0).h(0.0).scroll_y().child(
                    list(
                        "file-lines",
                        n,
                        |i| format!("file-line-{i}"),
                        move |app: &App, _cx: &Cx, i| {
                            let line = match &app.projects.pane.content {
                                Some(Content::Text(lines)) => {
                                    lines.get(i).cloned().unwrap_or_default()
                                }
                                _ => String::new(),
                            };
                            // An empty line keeps its height.
                            mono(
                                if line.is_empty() { " " } else { &line },
                                SIZE_UI,
                                LEADING,
                                ink,
                            )
                            .pad_xy(SPACE_3, 0.0)
                        },
                    )
                    .estimate(|_| LEADING),
                ),
            )
        }
        Some(Content::Image(path)) => page.child(
            weft::image::<App>(&weft::Picture::from_file(path))
                .key("file-image")
                .label(
                    path.file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                )
                .fit(weft::ImageFit::Contain)
                .grow(1.0)
                .w_full()
                .h(0.0)
                .pad(SPACE_3),
        ),
        Some(Content::Note(said)) => page
            .align(Align::Center)
            .pad_xy(SPACE_3, SPACE_5)
            .child(words(said, SIZE_UI, LEADING, ink).key("file-note")),
        None => page,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_to_a_file_in_the_folder_is_a_relative_path_that_stays_in_it() {
        assert_eq!(
            in_folder("notes/pears.md").as_deref(),
            Some("notes/pears.md")
        );
        assert_eq!(
            in_folder("./notes//pears.md#top").as_deref(),
            Some("notes/pears.md")
        );
        assert_eq!(
            in_folder("out/chart%20one.html").as_deref(),
            Some("out/chart one.html")
        );
        assert_eq!(in_folder("a.html?x=1").as_deref(), Some("a.html"));
    }

    #[test]
    fn a_link_that_is_an_address_an_absolute_path_a_hidden_file_or_a_way_out_is_not_a_file_to_show()
    {
        for no in [
            "",
            "https://example.com/a.html",
            "mailto:a@b.c",
            "file:///etc/passwd",
            "/etc/passwd",
            "#top",
            "?q=1",
            "\\share\\a",
            "../secret.txt",
            "notes/.hidden",
            ".agentcore/s.html",
            "a%5Cb",
            "%5Cshare",
            "%2Fetc/passwd",
            "%23top",
            "%3Fq=1",
            "javascript%3Aalert(1)",
            "file%3A///etc/passwd",
            "a%00b.txt",
            "a\0b.txt",
            "a%2",
            "%ff",
            "./",
        ] {
            assert_eq!(in_folder(no), None, "{no}");
        }
    }

    fn home() -> PathBuf {
        let home = std::env::temp_dir().join(format!("bate-pane-{}", std::process::id()));
        let bot = home.join("bots").join("b1");
        std::fs::create_dir_all(bot.join("out")).unwrap();
        std::fs::create_dir_all(bot.join(".agentcore")).unwrap();
        std::fs::write(bot.join(".agentcore").join("s.html"), "chat").unwrap();
        std::fs::create_dir_all(home.join("bots").join("b2")).unwrap();
        std::fs::write(bot.join("out").join("one.txt"), "one").unwrap();
        std::fs::write(home.join("bots").join("b2").join("secret.txt"), "no").unwrap();
        std::fs::write(home.join("app.db"), "no").unwrap();
        let _ = std::os::unix::fs::symlink(home.join("app.db"), bot.join("db.txt"));
        home
    }

    #[test]
    fn only_a_bots_own_files_are_found() {
        let home = home();
        let found = locate(&home, "b1", "out/one.txt").expect("its own file");
        assert!(found.ends_with("bots/b1/out/one.txt"));
        assert_eq!(locate(&home, "b1", "../b2/secret.txt"), None);
        assert_eq!(locate(&home, "b1", "db.txt"), None);
        assert_eq!(locate(&home, "b1", ".agentcore/s.html"), None);
        assert_eq!(locate(&home, "b1", "nothing.txt"), None);
        assert_eq!(locate(&home, "..", "app.db"), None);
        assert_eq!(locate(&home, "b/1", "out/one.txt"), None);
    }
}
