//! The projects page and the dialog for a new project or a project's bots (`Projects.tsx`,
//! `ProjectDialog.tsx`, `projects.ts`).
//!
//! The dialog is an `overlay()` the size of the window with the raised card in its middle, as the
//! add-ons' sheet is. Nothing is sent until Make, Save or Finish; then the commands go one after
//! the other (`set_project`, a `create_bot` and a `set_project` for each bot made from a name,
//! `add_roles`), each when the one before it was answered, so that a failure leaves the rest to
//! try again and never makes a second project.

use crate::addons::{self, Flow};
use crate::app::{App, Screen};
use crate::controls::words;
use crate::forms::{self, Kind};
use crate::sheet;
use crate::state::{Bot, Project};
use crate::tokens::*;
use crate::view::avatar;
use serde_json::{Value, json};
use weft::{
    Align, ColorExt, Cx, Edges, El, Justify, OpenOptions, Placement, Role, col, el, rich, row, span,
};

type V = El<App>;

/// At most this many bots in a project (the service refuses more).
pub const MAX_BOTS: usize = 20;

/// The panels the project pages ask for (`App::file_chosen`).
pub const FOLDER_PANEL: &str = "projects-folder";
pub const SETTINGS_FOLDER_PANEL: &str = "projects-settings-folder";
pub const ROLE_PANEL: &str = "projects-role";

/// The keys of the page and of the dialog's parts.
pub const NEW: &str = "projects-new";
pub const DIALOG: &str = "project-dialog";
pub const GO: &str = "project-dialog-go";
pub const CANCEL: &str = "project-dialog-cancel";

// ---- What `projects.ts` works out ----

/// The last part of a folder's path: the project's name until the person types one.
pub fn folder_name(path: &str) -> &str {
    path.split('/').rfind(|p| !p.is_empty()).unwrap_or("")
}

/// The bots whose name has the words typed, in the order given.
pub fn find_bots<'a>(bots: &'a [Bot], query: &str) -> Vec<&'a Bot> {
    let words = query.trim().to_lowercase();
    bots.iter()
        .filter(|b| b.name.to_lowercase().contains(&words))
        .collect()
}

/// A bot that another project has: it cannot be ticked (a bot is in at most one project).
pub fn taken_by<'a>(bot: &'a Bot, project: Option<&Project>) -> Option<&'a str> {
    bot.project
        .as_ref()
        .filter(|p| Some(p.id.as_str()) != project.map(|p| p.id.as_str()))
        .map(|p| p.name.as_str())
}

/// What `set_project` takes of a project: its fields as the service lists them, the id only when
/// it has one.
pub fn wire(p: &Project) -> Value {
    let mut v = json!({"name": p.name, "folder": p.folder, "bots": p.bots});
    if !p.id.is_empty() {
        v["id"] = json!(p.id);
    }
    if let Some(lead) = &p.lead {
        v["lead"] = json!(lead);
    }
    if let Some(instructions) = &p.instructions {
        v["instructions"] = json!(instructions);
    }
    if let Some(hosts) = &p.hosts {
        v["hosts"] = json!(hosts);
    }
    if let Some(c) = &p.connector {
        v["connector"] = json!({"name": c.name, "command": c.command, "args": c.args});
    }
    if let Some(w) = &p.workplace {
        v["workplace"] = json!(w);
    }
    v
}

/// A bot as the page's lists name it: its avatar's word, then its name.
pub fn bot_label(app: &App, id: &str) -> String {
    match app.state.bots.iter().find(|b| b.id == id) {
        Some(b) if !b.avatar.is_empty() => format!("{} {}", b.avatar, b.name),
        Some(b) => b.name.clone(),
        None => "(deleted bot)".to_owned(),
    }
}

// ---- The state ----

/// What the project pages keep that is not typed text.
#[derive(Default)]
pub struct Page {
    pub dialog: Option<Dialog>,
    pub room: crate::room::Page,
    pub settings: crate::project_settings::Page,
    pub pane: crate::pane::Page,
}

/// A bot to make with the project: from a name, or from a role file.
#[derive(Debug, Clone, PartialEq)]
pub struct Fresh {
    pub name: String,
    pub role: Option<RoleFile>,
}

/// What `read_roles` says of a role, as far as the dialog uses it.
#[derive(Debug, Clone, PartialEq)]
pub struct RoleFile {
    pub path: String,
    pub shipped: Option<String>,
    pub raises: Vec<String>,
}

#[derive(Debug)]
enum Job {
    /// `set_project` with the ticked bots.
    Saving(String),
    /// `create_bot` for the first name that has no role.
    Making(String),
    /// `set_project` with the bot just made put in.
    Adding(String),
    /// `add_roles`.
    Roles(String),
}

impl Job {
    fn key(&self) -> &str {
        match self {
            Job::Saving(k) | Job::Making(k) | Job::Adding(k) | Job::Roles(k) => k,
        }
    }
}

/// The dialog that is open.
pub struct Dialog {
    /// The project whose bots it changes; none for a new project.
    pub project: Option<String>,
    /// What the keys of its fields start with: the screen's prefix.
    prefix: &'static str,
    /// The project once it exists: a second try after a failure goes on with this one.
    made: Option<Project>,
    ticked: Vec<String>,
    fresh: Vec<Fresh>,
    raise: bool,
    error: String,
    job: Option<Job>,
    /// A role file that is being read, by the key of its request.
    reading: Option<String>,
    serial: u64,
}

impl Dialog {
    fn key(&self, name: &str) -> String {
        format!("{}dialog:{name}", self.prefix)
    }

    fn full(&self) -> bool {
        self.ticked.len() + self.fresh.len() >= MAX_BOTS
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

/// Opens the dialog: for a new project (`project` none), or for the bots of one.
pub fn open_dialog(app: &mut App, project: Option<&Project>, prefix: &'static str) {
    app.projects.dialog = Some(Dialog {
        project: project.map(|p| p.id.clone()),
        prefix,
        made: project.cloned(),
        ticked: project.map(|p| p.bots.clone()).unwrap_or_default(),
        fresh: Vec::new(),
        raise: false,
        error: String::new(),
        job: None,
        reading: None,
        serial: 0,
    });
    app.forms.forget_prefix(&format!("{prefix}dialog:"));
}

/// The dialog is shut (Cancel, Esc, a press on the scrim).
pub fn close_dialog(app: &mut App) {
    if let Some(d) = app.projects.dialog.take() {
        app.forms.forget_prefix(&format!("{}dialog:", d.prefix));
        app.state.unwatch(&format!("{}dialog:", d.prefix));
    }
}

/// The person asks for a new project (the sidebar's `+`, the palette): the projects page, with
/// the dialog for it open.
pub fn ask_new(app: &mut App) {
    app.go(Screen::Projects);
    open_dialog(app, None, "projects:");
}

/// What the screen asks for when it is shown.
pub fn enter(app: &mut App) -> Vec<String> {
    app.projects.dialog = None;
    Vec::new()
}

/// A panel of the project pages was answered with `path`.
pub fn chosen(app: &mut App, tag: &str, path: &std::path::Path) {
    let path = path.to_string_lossy().into_owned();
    match tag {
        FOLDER_PANEL => {
            if let Some(d) = &app.projects.dialog {
                let key = d.key("folder");
                app.forms.set(&key, &path);
            }
        }
        SETTINGS_FOLDER_PANEL => app.forms.set(crate::project_settings::FOLDER, &path),
        ROLE_PANEL => add_role(app, &path),
        _ => {}
    }
}

// ---- What the dialog does ----

fn name_of(app: &App, d: &Dialog) -> String {
    let folder = app.forms.value(&d.key("folder"), "");
    match app.forms.typed(&d.key("name")).filter(|n| !n.is_empty()) {
        Some(typed) => typed.to_owned(),
        None => folder_name(folder).to_owned(),
    }
}

fn tick(app: &mut App, id: &str) {
    if let Some(d) = &mut app.projects.dialog {
        match d.ticked.iter().position(|t| t == id) {
            Some(at) => {
                d.ticked.remove(at);
            }
            None => d.ticked.push(id.to_owned()),
        }
    }
}

fn add_name(app: &mut App) {
    let Some(d) = &mut app.projects.dialog else {
        return;
    };
    let key = d.key("botname");
    let name = app.forms.value(&key, "").trim().to_owned();
    if name.is_empty() || d.full() {
        return;
    }
    d.fresh.push(Fresh { name, role: None });
    app.forms.forget(&key);
}

fn add_role(app: &mut App, path: &str) {
    let path = path.trim().to_owned();
    let Some(d) = &mut app.projects.dialog else {
        return;
    };
    if path.is_empty()
        || d.full()
        || d.fresh
            .iter()
            .any(|f| f.role.as_ref().is_some_and(|r| r.path == path))
    {
        return;
    }
    d.serial += 1;
    let key = format!("{}dialog:role:{}", d.prefix, d.serial);
    d.reading = Some(key.clone());
    app.run(&key, "read_roles", json!({"paths": [path]}), &[]);
}

fn add_shipped(app: &mut App, shipped: &str) {
    let Some(d) = &mut app.projects.dialog else {
        return;
    };
    if d.full() {
        return;
    }
    d.serial += 1;
    let key = format!("{}dialog:role:{}", d.prefix, d.serial);
    d.reading = Some(key.clone());
    app.run(&key, "read_roles", json!({"shipped": [shipped]}), &[]);
}

fn remove_fresh(app: &mut App, at: usize) {
    if let Some(d) = &mut app.projects.dialog
        && at < d.fresh.len()
    {
        d.fresh.remove(at);
    }
}

/// Make, Save or Finish is pressed: the project is saved with the ticked bots, then the rest goes.
pub fn go(app: &mut App) {
    let Some(d) = &app.projects.dialog else {
        return;
    };
    if d.job.is_some() {
        return;
    }
    let name = name_of(app, d);
    if d.made.is_none() && name.trim().is_empty() {
        return;
    }
    let project = match &d.made {
        Some(p) => p.clone(),
        None => Project {
            name: name.trim().to_owned(),
            folder: app.forms.value(&d.key("folder"), "").trim().to_owned(),
            hosts: Some(Vec::new()),
            ..Project::default()
        },
    };
    let mut wire = wire(&Project {
        bots: d.ticked.clone(),
        lead: project.lead.clone().filter(|l| d.ticked.contains(l)),
        ..project
    });
    // A project that is made has no id yet.
    if wire["id"].is_null() {
        wire.as_object_mut().map(|o| o.remove("id"));
    }
    if let Some(d) = &mut app.projects.dialog {
        d.error.clear();
    }
    set_project_step(app, wire, false);
}

/// Takes the dialog's work as far as it can go: a request that was answered is read, the next is
/// sent; at the end the dialog closes, and a new project is opened. Called once the window has
/// taken in what the service said.
pub fn advance(app: &mut App) {
    read_role(app);
    loop {
        let Some(d) = &mut app.projects.dialog else {
            return;
        };
        let Some(job) = d.job.take() else {
            return;
        };
        let reply = match outcome(app, job.key()) {
            Outcome::Busy => {
                if let Some(d) = &mut app.projects.dialog {
                    d.job = Some(job);
                }
                return;
            }
            Outcome::Failed(why) => {
                if let Some(d) = &mut app.projects.dialog {
                    d.error = why;
                }
                return;
            }
            Outcome::Done(reply) => reply,
        };
        let d = app.projects.dialog.as_mut().expect("the dialog is open");
        match job {
            Job::Saving(_) => {
                let Some(saved) = project_of(&reply["project"]) else {
                    d.error = "the service did not say which project it made".to_owned();
                    return;
                };
                d.made = Some(saved);
            }
            Job::Making(_) => {
                let Some(bot) = reply["bot"]["id"].as_str() else {
                    d.error = "the service did not say which bot it made".to_owned();
                    return;
                };
                let mut saved = d.made.clone().expect("the project is made");
                saved.bots.push(bot.to_owned());
                let wire = wire(&saved);
                set_project_step(app, wire, true);
                continue;
            }
            Job::Adding(_) => {
                let Some(saved) = project_of(&reply["project"]) else {
                    d.error = "the service did not say which project it changed".to_owned();
                    return;
                };
                d.ticked.clone_from(&saved.bots);
                if let Some(at) = d.fresh.iter().position(|f| f.role.is_none()) {
                    d.fresh.remove(at);
                }
                d.made = Some(saved);
            }
            Job::Roles(_) => {
                finish(app);
                return;
            }
        }
        // The next thing to make: a bot from a name, else the roles, else done.
        let d = app.projects.dialog.as_mut().expect("the dialog is open");
        let saved = d.made.clone().expect("the project is made");
        if let Some(f) = d.fresh.iter().find(|f| f.role.is_none()) {
            let name = f.name.clone();
            d.serial += 1;
            let key = format!("{}dialog:run:{}", d.prefix, d.serial);
            d.job = Some(Job::Making(key.clone()));
            app.run(&key, "create_bot", json!({"name": name}), &[]);
            continue;
        }
        let roles: Vec<&RoleFile> = d.fresh.iter().filter_map(|f| f.role.as_ref()).collect();
        if roles.is_empty() {
            finish(app);
            return;
        }
        let paths: Vec<&str> = roles
            .iter()
            .filter(|r| r.shipped.is_none())
            .map(|r| r.path.as_str())
            .collect();
        let shipped: Vec<&str> = roles.iter().filter_map(|r| r.shipped.as_deref()).collect();
        let fields =
            json!({"projectId": saved.id, "paths": paths, "shipped": shipped, "raise": d.raise});
        d.serial += 1;
        let key = format!("{}dialog:run:{}", d.prefix, d.serial);
        d.job = Some(Job::Roles(key.clone()));
        app.run(&key, "add_roles", fields, &[]);
    }
}

/// `set_project` for a bot just made (`Adding`).
fn set_project_step(app: &mut App, project: Value, adding: bool) {
    let Some(d) = &mut app.projects.dialog else {
        return;
    };
    d.serial += 1;
    let key = format!("{}dialog:run:{}", d.prefix, d.serial);
    d.job = Some(if adding {
        Job::Adding(key.clone())
    } else {
        Job::Saving(key.clone())
    });
    app.run(&key, "set_project", json!({"project": project}), &[]);
}

/// The role file that was read comes in as a bot to make.
fn read_role(app: &mut App) {
    let Some(d) = &app.projects.dialog else {
        return;
    };
    let Some(key) = d.reading.clone() else {
        return;
    };
    let prefix = d.prefix;
    let reply = match outcome(app, &key) {
        Outcome::Busy => return,
        Outcome::Failed(why) => {
            if let Some(d) = &mut app.projects.dialog {
                d.reading = None;
                d.error = why;
            }
            return;
        }
        Outcome::Done(reply) => reply,
    };
    let Some(role) = reply["roles"].get(0) else {
        if let Some(d) = &mut app.projects.dialog {
            d.reading = None;
            d.error = "the service returned no role".to_owned();
        }
        return;
    };
    let strings = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect()
    };
    let fresh = Fresh {
        name: role["name"].as_str().unwrap_or_default().to_owned(),
        role: Some(RoleFile {
            path: role["path"].as_str().unwrap_or_default().to_owned(),
            shipped: role["shipped"].as_str().map(str::to_owned),
            raises: strings(&role["raises"]),
        }),
    };
    app.forms.forget(&format!("{prefix}dialog:rolepath"));
    if let Some(d) = &mut app.projects.dialog {
        d.reading = None;
        d.error.clear();
        d.fresh.push(fresh);
    }
}

/// Every step went: the dialog closes, and a new project is shown.
fn finish(app: &mut App) {
    let Some(d) = &app.projects.dialog else {
        return;
    };
    let (new, saved) = (d.project.is_none(), d.made.clone());
    close_dialog(app);
    if let (true, Some(saved)) = (new, saved) {
        app.open_project(&saved.id);
    }
}

fn project_of(v: &Value) -> Option<Project> {
    let p: Project = serde_json::from_value(v.clone()).ok()?;
    (!p.id.is_empty()).then_some(p)
}

/// How a request that was sent is going.
pub enum Outcome {
    Busy,
    Failed(String),
    Done(Value),
}

/// What became of the request under `key`: still on its way, refused, or answered.
pub fn outcome(app: &App, key: &str) -> Outcome {
    let saves = &app.state.pages.saves;
    if saves.busy(key) {
        return Outcome::Busy;
    }
    if let Some(why) = saves.error(key) {
        return Outcome::Failed(why.to_owned());
    }
    match saves.output(key) {
        Some(v) => Outcome::Done(v.clone()),
        None => Outcome::Failed("the connection to the service was lost".to_owned()),
    }
}

/// `button.crumb` and the slash after it: the project of the bot whose page it is; pressed, it
/// opens the project's Room.
pub(crate) fn crumb(k: &Tokens, project: &crate::state::BotProject) -> V {
    let id = project.id.clone();
    row()
        .align(Align::Center)
        .gap(SPACE_2)
        .shrink(1.0)
        .min_w(0.0)
        .pad_edges(Edges {
            left: 0.0,
            top: 0.0,
            right: SPACE_2,
            bottom: 0.0,
        })
        .child(
            crate::controls::button(k, "crumb".to_owned(), &project.name, false)
                .h(CONTROL_H)
                .max_w(CHIP_W)
                .shrink(1.0)
                .hover_fill(k.bg_hover)
                .on_press(move |app: &mut App| app.open_project(&id))
                .child(
                    weft::text(project.name.clone())
                        .max_lines(1)
                        .font_size(SIZE_UI)
                        .line_height(LEADING)
                        .color(k.fg_muted)
                        .shrink(1.0),
                ),
        )
        .child(
            weft::text("/")
                .font_size(SIZE_HEAD)
                .line_height(LEADING_HEAD)
                .color(k.fg_muted),
        )
}

/// What is to be done once the window has taken in what the service said: the dialog and the
/// deleting go on to their next request, a message that was sent empties the box, and what the
/// window watches follows the screen and the pane.
pub fn after_lines(app: &mut App) {
    advance(app);
    crate::project_settings::advance(app);
    crate::room::advance(app);
    crate::pane::after(app);
}

// ---- The page ----

/// `.note`: a paragraph in the quiet colour, `p`'s margins.
pub(crate) fn note(k: &Tokens, s: &str) -> V {
    words(s, SIZE_UI, LEADING, k.fg_muted)
}

/// `small` in a tile: a line of the small size.
pub(crate) fn small_line(k: &Tokens, s: &str) -> V {
    words(s, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
}

/// `small > code`: a path in the monospace font on the tile's fill.
pub(crate) fn code_line(k: &Tokens, s: &str) -> V {
    rich([span(s.to_owned())
        .mono()
        .color(k.fg_muted)
        .background(k.tile_fill())])
    .font_size(SIZE_SMALL)
    .line_height(LEADING_SMALL)
}

/// The screen's body, under its header.
pub fn body(app: &App, cx: &Cx, k: &Tokens) -> V {
    let projects = &app.state.projects;
    let mut flow = Flow::new();
    flow.push(
        0.0,
        0.0,
        row().child(
            forms::action(k, NEW, "New project…", Kind::Fill, false, true).on_press(
                |app: &mut App| {
                    open_dialog(app, None, "projects:");
                },
            ),
        ),
    );
    if projects.is_empty() {
        flow.p(note(k, "No projects yet."));
    }
    let tiles: Vec<V> = projects
        .iter()
        .map(|p| {
            let mut lines = vec![code_line(k, &p.folder)];
            let names: Vec<String> = p.bots.iter().map(|id| bot_label(app, id)).collect();
            lines.push(small_line(
                k,
                &format!(
                    "Bots: {}",
                    if names.is_empty() {
                        "none".to_owned()
                    } else {
                        names.join(", ")
                    }
                ),
            ));
            if let Some(why) = &p.connector_error {
                lines.push(addons::inline_error(k, why).key(format!("project-{}-error", p.id)));
            }
            let id = p.id.clone();
            let open = forms::action(
                k,
                format!("project-open-{}", p.id),
                "Open",
                Kind::Fill,
                true,
                true,
            )
            .label(format!("Open {}", p.name))
            .on_press(move |app: &mut App| app.open_project(&id));
            addons::tile(
                k,
                format!("project-row-{}", p.id),
                addons::tile_line(addons::what(k, &p.name, lines), vec![open]),
                Vec::new(),
            )
        })
        .collect();
    flow.push(SPACE_2, SPACE_2, addons::rows(tiles));
    addons::page_body("projects-page", THREAD_W, flow.col()).children(dialog(app, cx, k))
}

// ---- The dialog ----

/// A labelled field: the label over the box, `--space-1` between (`.fields.stack .field`).
pub(crate) fn field_block(k: &Tokens, label: &str, key: &str, inner: V, hint: Option<&str>) -> V {
    let mut c = col().gap(SPACE_1).child(
        words(label, SIZE_UI, LEADING, k.fg)
            .key(format!("{key}-label"))
            .role(Role::Text),
    );
    c = c.child(inner);
    if let Some(hint) = hint {
        c = c.child(small_line(k, hint));
    }
    c
}

/// `.find`: a box that takes the line, and what goes with it.
fn find_row(box_: V, buttons: Vec<V>) -> V {
    row()
        .pad_xy(0.0, SPACE_1)
        .gap(SPACE_2)
        .align(Align::Center)
        .child(box_.w(0.0).grow(1.0))
        .children(buttons)
}

fn fieldset(k: &Tokens, legend: &str, content: V) -> V {
    col()
        .role(Role::Group)
        .label(legend)
        .child(
            words(legend, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                .role(Role::Heading)
                .pad_edges(Edges {
                    bottom: SPACE_2,
                    ..Edges::default()
                }),
        )
        .child(content)
}

/// `label.row`: a checkbox, the bot's face and its name, with, under it, why it cannot be ticked.
fn bot_row(k: &Tokens, bot: &Bot, on: bool, other: Option<&str>, full: bool) -> V {
    let off = other.is_some() || (!on && full);
    let dim = |v: V| if off { v.opacity(0.6) } else { v };
    let mut name = col()
        .w(0.0)
        .grow(1.0)
        .child(dim(words(&bot.name, SIZE_UI, LEADING, k.fg)));
    if let Some(other) = other {
        name = name.child(small_line(
            k,
            &format!("In {other}: a bot is in one project"),
        ));
    }
    let id = bot.id.clone();
    let b = crate::controls::button(k, format!("dialog-bot-{}", bot.id), &bot.name, off)
        .role(Role::Checkbox)
        .checked(on)
        .w_full()
        .min_h(ROW_H)
        .pad_xy(SPACE_2, 0.0)
        .gap(SPACE_2)
        .child(dim(sheet::checkbox(k, on)))
        .child(dim(avatar(bot, AVATAR, k)))
        .child(name);
    if off {
        b
    } else {
        b.hover_fill(k.bg_hover)
            .on_press(move |app: &mut App| tick(app, &id))
    }
}

fn choose_button(k: &Tokens, key: &str, folder: bool, panel: &'static str) -> V {
    let words_of = if folder {
        "Choose folder…"
    } else {
        "Choose file…"
    };
    forms::action(k, key, words_of, Kind::Fill, false, true).on_press_with(move |_, act| {
        act.open_panel(
            panel,
            if folder {
                OpenOptions::new().directories(true).title("Choose folder")
            } else {
                OpenOptions::new().title("Choose file")
            },
        );
    })
}

/// The dialog, when one is open: a scrim that closes it, and the raised card.
pub fn dialog(app: &App, cx: &Cx, k: &Tokens) -> Vec<V> {
    let Some(d) = &app.projects.dialog else {
        return Vec::new();
    };
    let made_name = d.made.as_ref().map(|p| p.name.clone());
    let title = match (&d.project, &made_name) {
        (Some(_), Some(name)) => format!("Bots in {name}"),
        (None, Some(name)) => format!("Bots for {name}"),
        _ => "New project".to_owned(),
    };
    let name = name_of(app, d);
    let busy = d.busy();
    let (window_w, window_h) = cx.size();
    let room = window_h - 2.0 * SPACE_4;
    let actions_h = CONTROL_H + SPACE_2 + SPACE_4;

    let mut flow = Flow::new();
    flow.push(
        SPACE_5,
        SPACE_2,
        words(&title, SIZE_TITLE, LEADING, k.fg)
            .weight(WEIGHT_STRONG)
            .role(Role::Heading)
            .key("dialog-title"),
    );
    if d.made.is_none() {
        let folder_key = d.key("folder");
        let folder = forms::field(app, k, &folder_key, "Folder", "")
            .placeholder("Pick one, or type its whole path")
            .on_submit(|app: &mut App, _| go(app))
            .build(cx);
        flow.push(
            SPACE_3,
            SPACE_3,
            field_block(
                k,
                "Folder",
                &folder_key,
                find_row(
                    folder,
                    vec![choose_button(k, "dialog-choose-folder", true, FOLDER_PANEL)],
                ),
                Some("Its bots work in this folder. Leave it empty and Bate makes one."),
            ),
        );
        let name_key = d.key("name");
        let field = forms::field(app, k, &name_key, "Name", "")
            .max_len(80)
            .on_submit(|app: &mut App, _| go(app))
            .value(&name)
            .build(cx)
            .w_full();
        flow.push(
            SPACE_3,
            SPACE_3,
            field_block(k, "Name", &name_key, field, None),
        );
    }

    // The bots that are in it, ticked from a searchable list.
    let query = app.forms.value(&d.key("query"), "");
    let mut inner = col();
    if !app.state.bots.is_empty() {
        let key = d.key("query");
        inner = inner.child(field_block(
            k,
            "Find a bot",
            &key,
            forms::field(app, k, &key, "Find a bot", "")
                .build(cx)
                .w_full(),
            None,
        ));
    }
    let found = find_bots(&app.state.bots, query);
    let mut list = col().gap(SPACE_1).pad_xy(0.0, SPACE_2);
    for b in &found {
        list = list.child(bot_row(
            k,
            b,
            d.ticked.contains(&b.id),
            taken_by(b, d.made.as_ref()),
            d.full(),
        ));
    }
    inner = inner.child(list);
    if app.state.bots.is_empty() {
        inner = inner.child(note(k, "No bots yet. Make one below."));
    } else if found.is_empty() {
        inner = inner.child(note(k, "No bot has that name."));
    }
    flow.push(
        SPACE_3,
        SPACE_3,
        fieldset(
            k,
            &format!(
                "Bots in it: {} of {MAX_BOTS}",
                d.ticked.len() + d.fresh.len()
            ),
            inner,
        ),
    );

    // New bots: a name, a role file, a ready-made role.
    let full = d.full();
    let mut make = col();
    let botname_key = d.key("botname");
    let botname = forms::field(app, k, &botname_key, "Name of a new bot", "")
        .max_len(80)
        .on_submit(|app: &mut App, _| add_name(app))
        .build(cx);
    let typed = app.forms.value(&botname_key, "").trim().is_empty();
    make = make.child(field_block(
        k,
        "Name",
        &botname_key,
        find_row(
            botname,
            vec![
                forms::action(
                    k,
                    "dialog-add-name",
                    "Add",
                    Kind::Fill,
                    false,
                    !typed && !full,
                )
                .on_press(add_name),
            ],
        ),
        None,
    ));
    let role_key = d.key("rolepath");
    let rolepath = app.forms.value(&role_key, "").to_owned();
    let role_box = forms::field(app, k, &role_key, "Role file", "")
        .placeholder("Pick one, or type its whole path")
        .on_submit({
            let key = role_key.clone();
            move |app: &mut App, _| {
                let path = app.forms.value(&key, "").to_owned();
                add_role(app, &path);
            }
        })
        .build(cx);
    make = make.child(field_block(
        k,
        "Or from a role file",
        &role_key,
        find_row(
            role_box,
            vec![
                choose_button(k, "dialog-choose-role", false, ROLE_PANEL),
                forms::action(
                    k,
                    "dialog-add-role",
                    "Add",
                    Kind::Fill,
                    false,
                    !rolepath.trim().is_empty() && !full,
                )
                .on_press({
                    let key = role_key.clone();
                    move |app: &mut App| {
                        let path = app.forms.value(&key, "").to_owned();
                        add_role(app, &path);
                    }
                }),
            ],
        ),
        None,
    ));
    let has_lead = d.fresh.iter().any(|f| {
        f.role
            .as_ref()
            .is_some_and(|r| r.shipped.as_deref() == Some("lead"))
    });
    make = make.child(field_block(
        k,
        "Or a ready-made role",
        "dialog-lead",
        find_row(
            el().h(0.0),
            vec![
                forms::action(
                    k,
                    "dialog-add-lead",
                    "Add a Lead",
                    Kind::Fill,
                    false,
                    !full && !has_lead,
                )
                .on_press(|app: &mut App| add_shipped(app, "lead")),
            ],
        ),
        Some(
            "Lead hands work to the other bots with a command that checks it, and tells you what the check showed.",
        ),
    ));
    if !d.fresh.is_empty() {
        let tiles: Vec<V> = d
            .fresh
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let what = match &f.role {
                    Some(r) if r.shipped.is_some() => "ready-made role",
                    Some(_) => "from a role file",
                    None => "new",
                };
                addons::tile(
                    k,
                    format!("dialog-fresh-{i}"),
                    row()
                        .gap(SPACE_3)
                        .align(Align::Center)
                        .child(words(&f.name, SIZE_UI, LEADING, k.fg))
                        .child(small_line(k, what))
                        .child(el().grow(1.0))
                        .child(
                            crate::controls::ghost(
                                k,
                                format!("dialog-fresh-remove-{i}"),
                                &format!("Do not make {}", f.name),
                                "Remove",
                                false,
                            )
                            .on_press(move |app: &mut App| remove_fresh(app, i)),
                        ),
                    Vec::new(),
                )
            })
            .collect();
        make = make.child(addons::rows(tiles).pad_xy(0.0, SPACE_2));
    }
    let raised: Vec<String> = d
        .fresh
        .iter()
        .flat_map(|f| {
            f.role
                .iter()
                .flat_map(|r| r.raises.iter().map(|kind| format!("{}: {kind}", f.name)))
        })
        .collect();
    if !raised.is_empty() {
        make = make.child(
            crate::controls::button(
                k,
                "dialog-raise".to_owned(),
                "Let them do without asking",
                false,
            )
            .role(Role::Checkbox)
            .checked(d.raise)
            .w_full()
            .pad_xy(0.0, SPACE_1)
            .gap(SPACE_2)
            .align(Align::Start)
            .on_press(|app: &mut App| {
                if let Some(d) = &mut app.projects.dialog {
                    d.raise = !d.raise;
                }
            })
            .child(sheet::checkbox(k, d.raise))
            .child(
                words(
                    format!(
                        "Let them do without asking: {}. Left unchecked, these stay on ask.",
                        raised.join("; ")
                    ),
                    SIZE_UI,
                    LEADING,
                    k.fg,
                )
                .w(0.0)
                .grow(1.0),
            ),
        );
    }
    flow.push(
        SPACE_3,
        SPACE_3,
        fieldset(k, "New bot in this project", make),
    );
    if !d.error.is_empty() {
        flow.p(addons::error_line(k, &d.error).key("dialog-error"));
    }

    let label = match (&d.project, &d.made) {
        (Some(_), _) => "Save",
        (None, Some(_)) => "Finish",
        _ => "Make project",
    };
    let enabled = !busy && (d.made.is_some() || !name.trim().is_empty());
    let (fill, hover, ink) = if enabled {
        (k.ink, k.ink.mix(k.bg, 0.16), k.on_ink)
    } else {
        (k.tile_fill(), k.tile_fill(), k.fg_muted)
    };
    let go_button = crate::controls::button(k, GO.to_owned(), label, false)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .fill(fill)
        .justify(Justify::Center)
        .child(words(label, SIZE_UI, LEADING, ink).weight(500).max_lines(1));
    let go_button = if enabled {
        go_button.hover_fill(hover).on_press(go)
    } else {
        go_button.disabled(true)
    };
    let panel = col()
        .key(DIALOG)
        .role(Role::Dialog)
        .label(title.clone())
        .w_full()
        .max_w(THREAD_W)
        .max_h(room)
        .fill(k.bg_raised)
        .radius(RADIUS_L)
        .shadows(shadow_2(k.scheme))
        .on_press(|_: &mut App| {})
        .child(
            col()
                .key("dialog-body")
                .scroll_y()
                .shrink(1.0)
                .max_h(room - actions_h)
                .pad_xy(SPACE_5, 0.0)
                .child(flow.col()),
        )
        .child(
            row()
                .key("dialog-actions")
                .shrink(0.0)
                .gap(SPACE_2)
                .align(Align::Center)
                .pad_edges(Edges {
                    left: SPACE_5,
                    right: SPACE_5,
                    top: SPACE_2,
                    bottom: SPACE_4,
                })
                .child(go_button)
                .child(
                    crate::controls::button(k, CANCEL.to_owned(), "Cancel", false)
                        .h(CONTROL_H)
                        .pad_xy(SPACE_3, 0.0)
                        .fill(k.tile_fill())
                        .hover_fill(k.tile_fill_hover())
                        .on_press(close_dialog)
                        .child(words("Cancel", SIZE_UI, LEADING, k.fg).weight(500)),
                ),
        );
    vec![
        weft::overlay()
            .key("dialog-scrim")
            .enter(crate::controls::arrive())
            .exit(crate::controls::arrive())
            .placement(Placement::default().margin(0.0))
            .on_dismiss(close_dialog)
            .size(window_w, window_h)
            .pad(SPACE_4)
            .fill(k.scrim)
            .center()
            .on_press(close_dialog)
            .child(panel.enter(crate::controls::rise())),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::BotProject;

    fn bot(name: &str, project: Option<&str>) -> Bot {
        Bot {
            id: name.to_owned(),
            name: name.to_owned(),
            project: project.map(|p| BotProject {
                id: p.to_owned(),
                name: format!("Site {p}"),
            }),
            ..Bot::default()
        }
    }

    #[test]
    fn a_folders_name_is_the_projects_name_with_or_without_a_closing_slash() {
        assert_eq!(folder_name("/Users/me/code/my-site"), "my-site");
        assert_eq!(folder_name("/Users/me/code/my-site/"), "my-site");
        assert_eq!(folder_name(""), "");
    }

    #[test]
    fn the_list_of_bots_narrows_to_the_words_typed_whatever_their_case() {
        let all = [
            bot("Analyst", None),
            bot("Daisy", None),
            bot("Data cleaner", None),
        ];
        let names =
            |q: &str| -> Vec<&str> { find_bots(&all, q).iter().map(|b| b.name.as_str()).collect() };
        assert_eq!(names(" DA "), ["Daisy", "Data cleaner"]);
        assert_eq!(find_bots(&all, "").len(), 3);
    }

    #[test]
    fn a_bot_of_another_project_is_named_with_that_project_and_one_of_this_project_can_be_ticked() {
        let here = Project {
            id: "p1".to_owned(),
            name: "Site p1".to_owned(),
            ..Project::default()
        };
        assert_eq!(
            taken_by(&bot("a", Some("p2")), Some(&here)),
            Some("Site p2")
        );
        assert_eq!(taken_by(&bot("b", Some("p1")), Some(&here)), None);
        assert_eq!(taken_by(&bot("c", None), Some(&here)), None);
        assert_eq!(taken_by(&bot("d", Some("p2")), None), Some("Site p2"));
    }

    #[test]
    fn a_project_goes_to_the_service_with_the_fields_it_has_and_no_id_before_it_is_made() {
        let p = Project {
            name: "Site".to_owned(),
            folder: "/f".to_owned(),
            bots: vec!["b1".to_owned()],
            hosts: Some(vec![]),
            connector_error: Some("it did not start".to_owned()),
            ..Project::default()
        };
        assert_eq!(
            wire(&p),
            json!({"name": "Site", "folder": "/f", "bots": ["b1"], "hosts": []})
        );
        let q = Project {
            id: "p9".to_owned(),
            lead: Some("b1".to_owned()),
            ..p
        };
        assert_eq!(wire(&q)["id"], "p9");
        assert_eq!(wire(&q)["lead"], "b1");
        assert!(wire(&q).get("connectorError").is_none());
    }

    #[test]
    fn an_empty_read_roles_reply_clears_reading_and_sets_error() {
        let mut app = App::new(
            crate::bridge::Bridge::start(std::path::PathBuf::from("/nonexistent-bate-test.sock")),
            crate::zone::Zone::Fixed(0),
            Some(crate::app::picture_now()),
            None,
        );
        open_dialog(&mut app, None, "projects:");
        let key = "projects:dialog:role:1";
        app.projects.dialog.as_mut().unwrap().reading = Some(key.to_owned());
        app.state.pages.saves.done(key, json!({"roles": []}));

        read_role(&mut app);

        let d = app.projects.dialog.as_ref().unwrap();
        assert_eq!(d.reading, None);
        assert_eq!(d.error, "the service returned no role");
        assert!(d.fresh.is_empty());
    }
}
