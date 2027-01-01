//! What a bot shows or a program offers, in a pane beside the conversation: a bot's file, or one
//! of a project's surfaces (`Pane.tsx`, `pane.ts`). Only one pane is open at a time, this one or
//! the changes' (`changes.rs`), which it shares its keys, its width rules and its look with.
//!
//! A file is read off the bot's folder (or its project's) by the window itself, by strict path
//! rules: a bot's name made of letters and
//! digits, no part of the path starting with a dot, and never out of the folder. What it shows
//! is the file's text; a PNG or a JPEG is drawn, whole, in the middle of the pane, and so is an SVG,
//! with its source one press away; a document cannot be drawn here and says so. A page (`html`) is
//! seen in a window of its own, and the pane has its source. What draws the last two is the
//! [`Viewer`]; a window with none shows their text.
//!
//! The window tells the service which project's surfaces it shows and which surface it has open
//! (`watch_surfaces`), so that it hears of their changes and of no others.

use crate::app::App;
use crate::changes::{CLOSE, GRIP, PANE, PANE_W, SCRIM, cut_middle, placed};
use crate::controls::{self, Tip, mono, words};
use crate::panel;
use crate::resource::Resource;
use crate::surfaces;
use crate::tokens::*;
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use weft::Act;
use weft::{Align, Cx, Edges, El, Role, Scheme, col, list, row};

type V = El<App>;

/// The characters of a title that stay when it is cut (`cutMiddle`).
const TITLE_END: usize = 14;
/// A file is served up to this size.
const MAX_BYTES: u64 = 50 << 20;
/// How much of a file's text is shown.
const TEXT_BYTES: u64 = 2 << 20;
/// A page or an SVG is drawn up to this size.
const DRAWN_BYTES: u64 = 20 << 20;
const GONE: &str = "That file is not here.";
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
    /// An SVG, as the viewer drew it.
    Drawn(weft::Picture),
    Note(String),
}

/// A PNG, or why there is none.
pub type Drawn = Result<Vec<u8>, String>;

/// A page to see: what it says now, and what its window's Source button does.
pub struct Seen {
    pub title: String,
    /// The colours the person chose for Bate, when those are not the system's.
    pub dark: Option<bool>,
    pub read: Box<dyn Fn() -> Result<Vec<u8>, String>>,
    pub source: Box<dyn Fn()>,
}

/// What shows a page a bot made and draws its SVGs: `page_view`, or a test's stand-in.
pub trait Viewer {
    fn show(&self, page: Seen);
    /// `done` is called on this thread, now or later.
    fn draw(&self, svg: Vec<u8>, done: Box<dyn FnOnce(Drawn)>);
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
    viewer: Option<Rc<dyn Viewer>>,
    /// Ends with this window: a page opened from it may outlast it.
    here: Rc<()>,
    /// Which drawing of an SVG the pane waits for: what an earlier one gives is not shown.
    drawing: u64,
    /// The surface that is open: where it is read from, what is chosen.
    pub view: surfaces::View,
    /// What `watch_surfaces` was last given; none while it is the start's, no project.
    watching: Option<Value>,
}

impl Page {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Where the bots' folders are, as a window on another home has it.
    pub fn keep_home(&mut self, home: PathBuf) {
        self.home = Some(home);
    }

    /// What shows pages and draws SVGs.
    pub fn view_with(&mut self, viewer: Rc<dyn Viewer>) {
        self.viewer = Some(viewer);
    }

    pub(crate) fn viewer(&self) -> Option<Rc<dyn Viewer>> {
        self.viewer.clone()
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

/// Whether a file's name ends in one of `endings`.
fn ends_in(file: &Path, endings: &[&str]) -> bool {
    let ext = file.extension().and_then(|e| e.to_str());
    ext.is_some_and(|ext| endings.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

/// Whether a file is a picture the window draws by itself.
fn is_picture(file: &Path) -> bool {
    ends_in(file, &["png", "jpg", "jpeg"])
}

fn is_page(file: &Path) -> bool {
    ends_in(file, &["html", "htm"])
}

fn is_svg(file: &Path) -> bool {
    ends_in(file, &["svg"])
}

/// The bytes of a page or an SVG as it is now, for the viewer.
fn read_drawn(home: &Path, bot: &str, path: &str) -> Result<Vec<u8>, String> {
    let gone = || GONE.to_owned();
    let file = locate(home, bot, path).ok_or_else(gone)?;
    let there = std::fs::metadata(&file).map_err(|_| gone())?;
    if !there.is_file() {
        return Err(gone());
    }
    let mut bytes = Vec::new();
    (std::fs::File::open(&file))
        .and_then(|f| f.take(DRAWN_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| gone())?;
    if bytes.len() as u64 > DRAWN_BYTES {
        return Err("The file is too large to draw.".to_owned());
    }
    Ok(bytes)
}

fn read_file(home: &Path, bot: &str, path: &str) -> Content {
    let Some(file) = locate(home, bot, path) else {
        return Content::Note(GONE.to_owned());
    };
    let name = file
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    match std::fs::metadata(&file) {
        Ok(m) if m.is_file() && m.len() <= MAX_BYTES => {}
        Ok(m) if m.is_file() => return Content::Note(format!("{name} is too large to show.")),
        _ => return Content::Note(GONE.to_owned()),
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
        return Content::Note(GONE.to_owned());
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

/// A bot's file is opened from the conversation: a page in a window of its own, any other in the
/// pane.
pub fn open_file(app: &mut App, bot: &str, path: &str) {
    let home = app.projects.pane.home();
    let page = is_page(Path::new(path)) && locate(&home, bot, path).is_some();
    match app.projects.pane.viewer() {
        Some(viewer) if page => see_page(app, &*viewer, bot, path),
        _ => show_file(app, bot, path),
    }
}

fn see_page(app: &App, viewer: &dyn Viewer, bot: &str, path: &str) {
    let (home, proxy) = (app.projects.pane.home(), app.proxy().cloned());
    let (here, first) = (Rc::downgrade(&app.projects.pane.here), app.first_window());
    let (bot, path) = (bot.to_owned(), path.to_owned());
    let (of, at) = (bot.clone(), path.clone());
    viewer.show(Seen {
        title: path.rsplit('/').next().unwrap_or(&path).to_owned(),
        dark: match app.settings.look {
            crate::settings::Look::System => None,
            look => Some(look == crate::settings::Look::Dark),
        },
        read: Box::new(move || read_drawn(&home, &bot, &path)),
        source: Box::new(move || {
            let (bot, path) = (of.clone(), at.clone());
            let to = match here.strong_count() {
                0 => &first,
                _ => &proxy,
            };
            if let Some(proxy) = to {
                proxy.send(move |app: &mut App, act: &mut Act| {
                    show_file(app, &bot, &path);
                    app.show(act);
                });
            }
        }),
    });
}

/// A bot's file is shown in the pane: an SVG as a picture, where there is a viewer to draw it.
pub fn show_file(app: &mut App, bot: &str, path: &str) {
    let viewer = app.projects.pane.viewer();
    match viewer.filter(|_| is_svg(Path::new(path))) {
        Some(viewer) => draw(app, &*viewer, bot, path),
        None => show_source(app, bot, path),
    }
}

fn draw(app: &mut App, viewer: &dyn Viewer, bot: &str, path: &str) {
    let svg = read_drawn(&app.projects.pane.home(), bot, path);
    let svg = match svg {
        Ok(svg) => svg,
        Err(why) => return put(app, bot, path, Some(Content::Note(why))),
    };
    put(app, bot, path, None);
    let (now, proxy) = (app.projects.pane.drawing, app.proxy().cloned());
    viewer.draw(
        svg,
        Box::new(move |drawn| {
            let Some(proxy) = proxy else { return };
            proxy.send(move |app: &mut App, _: &mut Act| {
                let page = &mut app.projects.pane;
                if page.drawing == now && page.is_open() {
                    page.content = Some(match drawn {
                        Ok(png) => Content::Drawn(weft::Picture::from_bytes(png)),
                        Err(why) => Content::Note(why),
                    });
                }
            });
        }),
    );
}

/// The pane shows the text of a file, or the picture it is.
fn show_source(app: &mut App, bot: &str, path: &str) {
    let content = read_file(&app.projects.pane.home(), bot, path);
    put(app, bot, path, Some(content));
}

fn put(app: &mut App, bot: &str, path: &str, content: Option<Content>) {
    crate::changes::close(app);
    let page = &mut app.projects.pane;
    page.drawing += 1;
    page.content = content;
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
    // The chat that was under it is in sight again.
    app.maybe_mark_seen();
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

/// What the pane beside the sheet takes of the row: its width and the grip before it; nothing when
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
    let k = &k.on_ground();
    (!overlay).then(|| panel::beside(k, "pane-place", grip(k, width), aside(app, cx, k, width)))
}

/// The pane over the conversation, in a window too narrow to have it beside.
pub fn overlay(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some((width, true)) = frame(app, cx) else {
        return Vec::new();
    };
    let over = panel::Over {
        place: "pane-place",
        scrim: SCRIM,
        says: "Close the pane",
        close: CLOSE,
        shut: close,
        escape,
    };
    let ground = &k.on_ground();
    panel::float(
        cx,
        k,
        over,
        grip(ground, width),
        aside(app, cx, ground, width),
    )
}

fn grip(k: &Tokens, width: f32) -> V {
    panel::grip(
        k,
        GRIP,
        "Resize the pane",
        width,
        |app| &mut app.projects.pane.want,
        |app| &mut app.projects.pane.grip,
    )
}

/// `aside.pane`: its head, on the line of the chat's header, and what is shown under it.
fn aside(app: &App, cx: &Cx, k: &Tokens, width: f32) -> V {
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
        .titlebar()
        .h(WINDOW_BAR_H)
        .shrink(0.0)
        .gap(SPACE_2)
        .align(Align::Center)
        .child(name.role(Role::Heading).label(title.clone()).tip(title))
        .children(other_way(app, k))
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
        .h_full()
        .fill(k.bg)
        .pad_edges(Edges {
            top: 0.0,
            right: SPACE_3,
            bottom: SPACE_3,
            // With the grip before it, the same way in as at its other side.
            left: SPACE_3 - SPACE_2,
        })
        .children(panel::under_buttons(cx, width))
        .child(head)
        .child(inner)
}

/// The button of a page's source that shows the page, and of an SVG that shows its source, or the
/// picture again.
fn other_way(app: &App, k: &Tokens) -> Option<V> {
    let page = &app.projects.pane;
    let Some(Shown::File { bot, path }) = &page.open else {
        return None;
    };
    page.viewer.as_ref()?;
    let file = Path::new(path);
    let text = matches!(page.content, Some(Content::Text(_)));
    let says = match (is_page(file), is_svg(file)) {
        (true, _) => "See page",
        (_, true) if text => "Picture",
        (_, true) => "Source",
        _ => return None,
    };
    let (bot, path) = (bot.clone(), path.clone());
    let button = controls::action(k, "pane-other-way", says, controls::Kind::Fill, true, true);
    Some(button.on_press(
        move |app: &mut App| match (is_page(Path::new(&path)), text) {
            (true, _) => open_file(app, &bot, &path),
            (_, true) => show_file(app, &bot, &path),
            _ => show_source(app, &bot, &path),
        },
    ))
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
                col()
                    .key("file-text")
                    .grow(1.0)
                    .h(0.0)
                    .pad_xy(0.0, SPACE_3)
                    .scroll_y()
                    .child(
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
        Some(Content::Image(path)) => page.child(picture(
            &weft::Picture::from_file(path),
            path.file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        )),
        Some(Content::Drawn(drawn)) => page.child(picture(
            drawn,
            match &app.projects.pane.open {
                Some(Shown::File { path, .. }) => path.clone(),
                _ => String::new(),
            },
        )),
        Some(Content::Note(said)) => page
            .align(Align::Center)
            .pad_xy(SPACE_3, SPACE_5)
            .child(words(said, SIZE_UI, LEADING, ink).key("file-note")),
        None => page,
    }
}

fn picture(of: &weft::Picture, says: String) -> V {
    weft::image::<App>(of)
        .key("file-image")
        .label(says)
        .fit(weft::ImageFit::Contain)
        .grow(1.0)
        .w_full()
        .h(0.0)
        .pad(SPACE_3)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
