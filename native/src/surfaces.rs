//! A project's Surfaces (`Surfaces.tsx`, `surface.ts`): the list of what the project's program
//! offers, and one surface drawn in the pane, one part at a time, as a table, a tree, code, a
//! notice or a live frame. What the program sends is only ever drawn as text.

use crate::addons::Tab;
use crate::app::{App, Screen};
use crate::controls::{self, mono, words};
use crate::forms::{self, Kind};
use crate::icons::{Glyph, sign};
use crate::pane;
use crate::projects::{note, small_line};
use crate::resource::Resource;
use crate::state::Project;
use crate::tokens::*;
use serde_json::{Value, json};
use std::collections::HashSet;
use weft::{
    Align, Color, Cx, El, Justify, Role, Shadow, Span, Track, col, el, rich, row, span, text,
    wrap_row,
};

type V = El<App>;

/// Items asked for at a time; the service never sends more than 500 whatever is asked.
pub const PART: usize = 100;
/// A cell of more characters than this wraps; a shorter one stays on its line. About what
/// `--control-w` holds.
const LONG: usize = 32;
/// Longest text drawn in one field of a notice or frame surface.
const MAX_FIELD_CHARS: usize = 4_000;
/// Most entries or list items taken from one notice or frame payload.
const MAX_ITEMS: usize = 200;
/// Most sections taken from one frame payload.
const MAX_SECTIONS: usize = 64;

/// What the list and the surface in the pane are read under.
pub const LIST: &str = "surfaces:list";
/// The part of the surface that is open.
pub const READ: &str = "pane:surface";
const ACT: &str = "pane:act";
const WATCH_LIST: &[&str] = &["surfaces_changed", "projects_changed"];
const WATCH_PART: &[&str] = &["surface_changed", "projects_changed"];

/// What the list says of a surface: its name, the words of its kind and what it is.
pub fn kind_name(kind: &str) -> &'static str {
    match kind {
        "table" => "Table",
        "tree" => "Tree",
        "notice" => "Notice",
        "frame" => "Frame",
        _ => "Code",
    }
}

// ---- What `surface.ts` works out ----

/// One node of a tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub depth: usize,
}

/// One declarative section of a live `frame` surface.
#[derive(Debug, Clone, PartialEq)]
pub enum FrameSection {
    KeyValue {
        heading: Option<String>,
        entries: Vec<(String, String)>,
    },
    List {
        heading: Option<String>,
        items: Vec<String>,
    },
    Progress {
        label: String,
        value: f64,
        max: f64,
    },
    Markdown {
        heading: Option<String>,
        text: String,
    },
}

/// What a surface holds, as the part says it.
#[derive(Debug, Clone, PartialEq)]
pub enum Items {
    Table {
        columns: Vec<String>,
        rows: Vec<(String, Vec<String>)>,
    },
    Tree(Vec<Node>),
    Code {
        language: String,
        lines: Vec<String>,
    },
    Notice {
        severity: String,
        title: String,
        body: String,
        metrics: Vec<(String, String)>,
    },
    Frame {
        title: String,
        subtitle: Option<String>,
        status: Option<String>,
        sections: Vec<FrameSection>,
    },
}

fn bounded(s: &str) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(MAX_FIELD_CHARS).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

fn opt_text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(bounded)
}

fn value_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn parse_pairs(v: &Value) -> Vec<(String, String)> {
    match v {
        Value::Array(arr) => arr
            .iter()
            .take(MAX_ITEMS)
            .filter_map(|item| match item {
                Value::Object(obj) => {
                    let key = obj
                        .get("label")
                        .or_else(|| obj.get("key"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let val = value_text(obj.get("value").unwrap_or(&Value::Null));
                    if key.is_empty() && val.is_empty() {
                        None
                    } else {
                        Some((bounded(key), bounded(&val)))
                    }
                }
                Value::Array(pair) if pair.len() >= 2 => {
                    let key = value_text(&pair[0]);
                    let val = value_text(&pair[1]);
                    Some((bounded(&key), bounded(&val)))
                }
                _ => None,
            })
            .collect(),
        Value::Object(map) => map
            .iter()
            .take(MAX_ITEMS)
            .map(|(k, v)| (bounded(k), bounded(&value_text(v))))
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_frame_section(v: &Value) -> Option<FrameSection> {
    let kind = v["kind"].as_str().or_else(|| v["type"].as_str())?;
    let heading = opt_text(&v["heading"]).or_else(|| opt_text(&v["title"]));
    match kind {
        "key_value" | "keyValue" | "kv" => {
            let entries = if !v["entries"].is_null() {
                parse_pairs(&v["entries"])
            } else {
                parse_pairs(&v["items"])
            };
            Some(FrameSection::KeyValue { heading, entries })
        }
        "list" => {
            let items = v["items"]
                .as_array()
                .into_iter()
                .flatten()
                .take(MAX_ITEMS)
                .map(|item| bounded(&value_text(item)))
                .collect();
            Some(FrameSection::List { heading, items })
        }
        "progress" => Some(FrameSection::Progress {
            label: bounded(
                v["label"]
                    .as_str()
                    .or_else(|| v["heading"].as_str())
                    .or_else(|| v["title"].as_str())
                    .unwrap_or_default(),
            ),
            value: v["value"].as_f64().unwrap_or(0.0),
            max: v["max"].as_f64().unwrap_or(100.0),
        }),
        "markdown" | "text" => Some(FrameSection::Markdown {
            heading,
            text: bounded(
                v["text"]
                    .as_str()
                    .or_else(|| v["body"].as_str())
                    .unwrap_or_default(),
            ),
        }),
        _ => None,
    }
}

/// A named action of the surface.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub tool: String,
    pub label: String,
    /// It takes words the person writes.
    pub input: bool,
}

/// One part of a surface's content (`read_surface`).
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Where this part begins in the whole, and how many items the whole has.
    pub offset: usize,
    pub total: usize,
    /// The tools the person's choosing and opening call.
    pub select: Option<String>,
    pub open: Option<String>,
    pub actions: Vec<Action>,
    pub items: Items,
}

impl Part {
    pub fn from_value(v: &Value) -> Option<Part> {
        let strings = |v: &Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .map(|s| s.as_str().unwrap_or_default().to_owned())
                .collect()
        };
        let items = match v["kind"].as_str()? {
            "table" => Items::Table {
                columns: strings(&v["columns"]),
                rows: v["rows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| {
                        (
                            r["id"].as_str().unwrap_or_default().to_owned(),
                            strings(&r["cells"]),
                        )
                    })
                    .collect(),
            },
            "tree" => Items::Tree(
                v["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|n| Node {
                        id: n["id"].as_str().unwrap_or_default().to_owned(),
                        label: n["label"].as_str().unwrap_or_default().to_owned(),
                        depth: n["depth"].as_u64().unwrap_or_default() as usize,
                    })
                    .collect(),
            ),
            "code" => Items::Code {
                language: v["language"].as_str().unwrap_or_default().to_owned(),
                lines: strings(&v["lines"]),
            },
            "notice" => Items::Notice {
                severity: bounded(v["severity"].as_str().unwrap_or("info")),
                title: bounded(v["title"].as_str().unwrap_or_default()),
                body: bounded(
                    v["body"]
                        .as_str()
                        .or_else(|| v["message"].as_str())
                        .unwrap_or_default(),
                ),
                metrics: parse_pairs(&v["metrics"]),
            },
            "frame" => Items::Frame {
                title: bounded(v["title"].as_str().unwrap_or_default()),
                subtitle: opt_text(&v["subtitle"]),
                status: opt_text(&v["status"]),
                sections: v["sections"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(MAX_SECTIONS)
                    .filter_map(parse_frame_section)
                    .collect(),
            },
            _ => return None,
        };
        let total = match v["total"].as_u64() {
            Some(n) => n as usize,
            None => match &items {
                Items::Notice {
                    title,
                    body,
                    metrics,
                    ..
                } => usize::from(!title.is_empty() || !body.is_empty() || !metrics.is_empty()),
                Items::Frame {
                    title,
                    subtitle,
                    status,
                    sections,
                } => {
                    if !sections.is_empty() {
                        sections.len()
                    } else {
                        usize::from(!title.is_empty() || subtitle.is_some() || status.is_some())
                    }
                }
                Items::Table { .. } | Items::Tree(_) | Items::Code { .. } => 0,
            },
        };
        Some(Part {
            offset: v["offset"].as_u64().unwrap_or_default() as usize,
            total,
            select: v["select"].as_str().map(str::to_owned),
            open: v["open"].as_str().map(str::to_owned),
            actions: v["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| Action {
                    tool: a["tool"].as_str().unwrap_or_default().to_owned(),
                    label: a["label"].as_str().unwrap_or_default().to_owned(),
                    input: a["input"].as_bool().unwrap_or(false),
                })
                .collect(),
            items,
        })
    }

    fn count(&self) -> usize {
        match &self.items {
            Items::Table { rows, .. } => rows.len(),
            Items::Tree(nodes) => nodes.len(),
            Items::Code { lines, .. } => lines.len(),
            Items::Notice {
                title,
                body,
                metrics,
                ..
            } => usize::from(!title.is_empty() || !body.is_empty() || !metrics.is_empty()),
            Items::Frame {
                title,
                subtitle,
                status,
                sections,
            } => {
                if !sections.is_empty() {
                    sections.len()
                } else {
                    usize::from(!title.is_empty() || subtitle.is_some() || status.is_some())
                }
            }
        }
    }

    /// "101 to 200 of 1200".
    pub fn range(&self) -> String {
        match self.count() {
            0 => "Nothing here".to_owned(),
            n => format!(
                "{} to {} of {}",
                self.offset.saturating_add(1),
                self.offset.saturating_add(n),
                self.total
            ),
        }
    }

    /// Where the next part begins, if there is one.
    pub fn next_offset(&self) -> Option<usize> {
        let end = self.offset.saturating_add(self.count());
        (end < self.total).then_some(end)
    }

    /// Where the part before begins, if there is one.
    pub fn prev_offset(&self) -> Option<usize> {
        (self.offset > 0).then(|| self.offset.saturating_sub(PART))
    }

    /// Where to look instead when the content shrank under the part that was open: its last part.
    pub fn clamp_offset(&self) -> usize {
        if self.count() == 0 && self.offset > 0 {
            (self.total.saturating_sub(1) / PART) * PART
        } else {
            self.offset
        }
    }
}

/// A node that shows: its place in the part, and whether it has children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    pub index: usize,
    pub has_children: bool,
}

/// The nodes that show: those not under a collapsed node (the next nodes that are deeper than it).
pub fn visible_nodes(nodes: &[Node], collapsed: &HashSet<String>) -> Vec<Shown> {
    let mut shown = Vec::new();
    let mut hidden_below: Option<usize> = None;
    for (index, n) in nodes.iter().enumerate() {
        if hidden_below.is_some_and(|d| n.depth > d) {
            continue;
        }
        hidden_below = None;
        shown.push(Shown {
            index,
            has_children: nodes
                .get(index + 1)
                .is_some_and(|next| next.depth > n.depth),
        });
        if collapsed.contains(&n.id) {
            hidden_below = Some(n.depth);
        }
    }
    shown
}

// ---- The state of the surface in the pane ----

/// What the person did to the surface that is open.
#[derive(Default)]
pub struct View {
    pub offset: usize,
    pub selected: Option<String>,
    collapsed: HashSet<String>,
    /// The key the last action was run under: a surface's own, so one surface's result is not
    /// another's.
    serial: u64,
    /// The last action took words the person wrote.
    with_text: bool,
}

fn act_key(app: &App) -> String {
    format!("{ACT}:{}", app.projects.pane.view.serial)
}

/// A surface is open in the pane: it is read from its start.
pub fn open(app: &mut App, project: &str, uri: &str) {
    let serial = app.projects.pane.view.serial + 1;
    app.projects.pane.view = View {
        serial,
        ..View::default()
    };
    app.state.unwatch("pane:surface");
    app.forms.forget_prefix("pane:input:");
    read(app, project, uri);
}

fn read(app: &mut App, project: &str, uri: &str) {
    let offset = app.projects.pane.view.offset;
    app.watch(Resource::new(
        READ,
        "read_surface",
        json!({"projectId": project, "uri": uri, "offset": offset, "limit": PART}),
        WATCH_PART,
    ));
}

/// The surface that is open: its project and address.
fn shown(app: &App) -> Option<(String, String)> {
    match &app.projects.pane.open {
        Some(pane::Shown::Surface { project, uri, .. }) => Some((project.clone(), uri.clone())),
        _ => None,
    }
}

fn part(app: &App) -> Option<Part> {
    Part::from_value(app.state.pages.get(READ)?)
}

/// Once the service has said something: a part that is empty past the start (the content shrank)
/// is read again from the last part there is.
pub fn follow(app: &mut App) {
    let Some((project, uri)) = shown(app) else {
        return;
    };
    let Some(p) = part(app) else {
        return;
    };
    let view = &mut app.projects.pane.view;
    let at = p.clamp_offset();
    if p.offset == view.offset && at != view.offset {
        view.offset = at;
        read(app, &project, &uri);
    }
}

fn move_to(app: &mut App, to: usize) {
    let Some((project, uri)) = shown(app) else {
        return;
    };
    app.projects.pane.view.offset = to;
    read(app, &project, &uri);
}

/// A tool of the program, with what was chosen (and written); the surface is read again after it.
fn act(app: &mut App, tool: &str, target: Option<String>, words: Option<String>) {
    let Some((project, uri)) = shown(app) else {
        return;
    };
    let mut fields = json!({"projectId": project, "uri": uri, "tool": tool});
    if let Some(target) = target {
        fields["target"] = json!(target);
    }
    app.projects.pane.view.with_text = words.is_some();
    if let Some(words) = words {
        fields["text"] = json!(words);
    }
    let key = act_key(app);
    app.run(&key, "act_surface", fields, &[READ]);
}

fn choose(app: &mut App, id: &str) {
    app.projects.pane.view.selected = Some(id.to_owned());
    if let Some(tool) = part(app).and_then(|p| p.select) {
        act(app, &tool, Some(id.to_owned()), None);
    }
}

/// Opens an item, where the surface has a tool for opening: Enter, or a double click.
fn open_item(app: &mut App, id: &str) {
    if let Some(tool) = part(app).and_then(|p| p.open) {
        act(app, &tool, Some(id.to_owned()), None);
    }
}

fn collapse(app: &mut App, id: &str) {
    let c = &mut app.projects.pane.view.collapsed;
    if !c.remove(id) {
        c.insert(id.to_owned());
    }
}

/// What the last action said: whether it went, and the words.
fn result(app: &App) -> Option<(bool, String)> {
    let key = act_key(app);
    let saves = &app.state.pages.saves;
    if let Some(why) = saves.error(&key) {
        return Some((false, why.to_owned()));
    }
    let out = saves.output(&key)?;
    let ok = out["ok"].as_bool().unwrap_or(false);
    let said = out["text"].as_str().unwrap_or_default();
    Some((
        ok,
        if !said.is_empty() {
            said.to_owned()
        } else if !ok {
            "That did not work.".to_owned()
        } else if !app.projects.pane.view.with_text {
            "Done.".to_owned()
        } else {
            "Saved.".to_owned()
        },
    ))
}

// ---- The list ----

/// What the screen asks for when it is shown.
pub fn enter(app: &mut App) -> Vec<String> {
    if let Some(id) = app.project.clone() {
        app.watch(Resource::new(
            LIST,
            "list_surfaces",
            json!({"projectId": id}),
            WATCH_LIST,
        ));
    }
    Vec::new()
}

/// `.empty`: a line, and under it the button that says what to do.
fn empty(lines: Vec<V>, button: V) -> V {
    col()
        .key("surfaces-empty")
        .align(Align::Center)
        .gap(SPACE_2)
        .pad_xy(SPACE_3, SPACE_5)
        .children(lines)
        .child(button)
}

/// The screen's body, under its header.
pub fn body(app: &App, _cx: &Cx, k: &Tokens, project: &Project) -> V {
    let listed = app.state.pages.get(LIST);
    let failed = app.state.pages.error(LIST);
    let id = project.id.clone();
    let again = {
        let id = id.clone();
        forms::action(k, "surfaces-again", "Try again", Kind::Fill, false, true).on_press(
            move |app: &mut App| {
                app.watch(Resource::new(
                    LIST,
                    "list_surfaces",
                    json!({"projectId": id}),
                    WATCH_LIST,
                ));
            },
        )
    };
    let inner = if let Some(why) = failed {
        empty(vec![forms::error(k, why).key("surfaces-error")], again)
    } else if let Some(listed) = listed {
        let surfaces = listed["surfaces"].as_array().cloned().unwrap_or_default();
        if surfaces.is_empty() {
            empty(
                vec![words(
                    "No surfaces yet. A workplace's program fills them.",
                    SIZE_UI,
                    LEADING,
                    k.fg,
                )],
                forms::action(
                    k,
                    "surfaces-workplaces",
                    "See workplaces",
                    Kind::Fill,
                    false,
                    true,
                )
                .on_press(|app: &mut App| {
                    app.go(Screen::Addons);
                    crate::addons::show(app, Tab::Workplaces);
                }),
            )
        } else {
            let current = match &app.projects.pane.open {
                Some(pane::Shown::Surface {
                    project: p, uri, ..
                }) if *p == id => Some(uri.as_str()),
                _ => None,
            };
            col()
                .key("surfaces")
                .role(Role::List)
                .label("Surfaces of the project")
                .gap(SPACE_0)
                .pad_xy(0.0, SPACE_2)
                .children(surfaces.iter().map(|s| {
                    let uri = s["uri"].as_str().unwrap_or_default().to_owned();
                    let name = s["name"].as_str().unwrap_or_default().to_owned();
                    let kind = kind_name(s["kind"].as_str().unwrap_or_default());
                    let line = match s["description"].as_str().filter(|d| !d.is_empty()) {
                        Some(d) => format!("{kind}: {d}"),
                        None => kind.to_owned(),
                    };
                    let on = current == Some(uri.as_str());
                    let (project, shown_uri, shown_name) = (id.clone(), uri.clone(), name.clone());
                    controls::button(k, format!("surface-{uri}"), &name, false)
                        .w_full()
                        .pad_xy(SPACE_2, SPACE_2)
                        .justify(weft::Justify::Start)
                        .fill(if on {
                            k.bg_current
                        } else {
                            weft::Color::TRANSPARENT
                        })
                        .hover_fill(if on { k.bg_current } else { k.bg_hover })
                        .child(
                            col()
                                .w(0.0)
                                .grow(1.0)
                                .child(words(&name, SIZE_UI, LEADING, k.fg))
                                .child(small_line(k, &line)),
                        )
                        .on_press(move |app: &mut App| {
                            pane::show_surface(app, &project, &shown_uri, &shown_name)
                        })
                }))
        }
    } else {
        note(k, "Loading…").key("surfaces-loading")
    };
    forms::page("surfaces-page", THREAD_W, inner)
}

// ---- The surface in the pane ----

/// A button of the surface's tools: small ghost buttons for the pager, plain ones for the tools.
fn tools(cx: &Cx, app: &App, k: &Tokens, p: &Part) -> V {
    let selected = app.projects.pane.view.selected.clone();
    let mut r = wrap_row()
        .key("surface-tools")
        .gap(SPACE_2)
        .line_gap(SPACE_2)
        .align(Align::Center)
        .pad_xy(0.0, SPACE_1);
    for a in &p.actions {
        if a.input {
            let key = format!("pane:input:{}", a.tool);
            let (tool, target, field) = (a.tool.clone(), selected.clone(), key.clone());
            let submit = move |app: &mut App| {
                let words = app.forms.value(&field, "").to_owned();
                act(app, &tool, target_of(app, &target), Some(words));
                app.forms.forget(&field);
            };
            let submit2 = submit.clone();
            r = r.child(
                row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(
                        forms::field(app, k, &key, &a.label, "")
                            .placeholder(&a.label)
                            .max_len(2000)
                            .on_submit(move |app: &mut App, _| submit2(app))
                            .build(cx)
                            .min_w(CONTROL_W),
                    )
                    .child(
                        forms::action(
                            k,
                            format!("surface-act-{}", a.tool),
                            &a.label,
                            Kind::Fill,
                            false,
                            true,
                        )
                        .on_press(submit),
                    ),
            );
        } else {
            let (tool, target) = (a.tool.clone(), selected.clone());
            r = r.child(
                forms::action(
                    k,
                    format!("surface-act-{}", a.tool),
                    &a.label,
                    Kind::Fill,
                    false,
                    true,
                )
                .on_press(move |app: &mut App| {
                    let target = target_of(app, &target);
                    act(app, &tool, target, None)
                }),
            );
        }
    }
    if p.prev_offset().is_some() || p.next_offset().is_some() {
        let (prev, next) = (p.prev_offset(), p.next_offset());
        r = r.child(el().grow(1.0)).child(
            row()
                .gap(SPACE_1)
                .align(Align::Center)
                .child(small_line(k, &p.range()).key("surface-range"))
                .child(
                    forms::action(
                        k,
                        "surface-previous",
                        "Previous",
                        Kind::Fill,
                        true,
                        prev.is_some(),
                    )
                    .on_press(move |app: &mut App| {
                        if let Some(to) = prev {
                            move_to(app, to)
                        }
                    }),
                )
                .child(
                    forms::action(k, "surface-next", "Next", Kind::Fill, true, next.is_some())
                        .on_press(move |app: &mut App| {
                            if let Some(to) = next {
                                move_to(app, to)
                            }
                        }),
                ),
        );
    }
    r
}

/// What was chosen when the tool was drawn, or now: the window keeps one choice.
fn target_of(app: &App, drawn: &Option<String>) -> Option<String> {
    app.projects
        .pane
        .view
        .selected
        .clone()
        .or_else(|| drawn.clone())
}

/// `[aria-selected]`: a row, node or line that can be chosen is filled when it is chosen, and
/// has a bar at its start (`inset 3px 0 0 ink`). A press chooses it, a double click opens it.
fn pickable(k: &Tokens, id: &str, on: bool, key: String, cell: V, first: bool) -> V {
    let (press_id, key_id, open_id) = (id.to_owned(), id.to_owned(), id.to_owned());
    let mut c = cell
        .fill(if on {
            k.bg_current
        } else {
            weft::Color::TRANSPARENT
        })
        .hover_fill(if on { k.bg_current } else { k.bg_hover })
        .cursor(weft::Cursor::Pointer)
        .on_press(move |app: &mut App| choose(app, &press_id))
        .on_double_click(move |app: &mut App| open_item(app, &open_id));
    if first {
        c = c
            .key(key)
            .focusable()
            .focus_ring(k.accent)
            .on_key(move |app: &mut App, ev| match ev.key.as_str() {
                "Enter" => {
                    open_item(app, &key_id);
                    true
                }
                " " => {
                    choose(app, &key_id);
                    true
                }
                _ => false,
            });
        if on {
            c = c.shadow(Shadow::inset(3.0, 0.0, 0.0, 0.0, k.ink));
        }
    }
    c
}

fn table(app: &App, k: &Tokens, columns: &[String], rows: &[(String, Vec<String>)], p: &Part) -> V {
    let can = p.select.is_some() || p.open.is_some();
    let selected = app.projects.pane.view.selected.as_deref();
    // The head stays at the top of the body's scroller while the rows pass under it.
    let mut grid = el()
        .grid(columns.iter().map(|_| Track::Auto))
        .sticky_rows(1);
    for c in columns {
        grid = grid.child(
            row()
                .align(Align::Center)
                .min_h(CONTROL_H)
                .pad_xy(SPACE_3, 0.0)
                .fill(k.bg_soft)
                .child(
                    text(c.clone())
                        .max_lines(1)
                        .font_size(SIZE_SMALL)
                        .line_height(LEADING_SMALL)
                        .weight(WEIGHT_STRONG)
                        .color(k.fg_muted),
                ),
        );
    }
    for (i, (id, cells)) in rows.iter().enumerate() {
        let on = can && selected == Some(id.as_str());
        for (j, c) in cells.iter().enumerate() {
            let long = c.chars().count() > LONG;
            let mut t = text(c.clone())
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .color(k.fg);
            if !long {
                t = t.max_lines(1);
            }
            let mut cell = row()
                .align(Align::Center)
                .min_h(CONTROL_H)
                .pad_xy(SPACE_3, 0.0);
            if long {
                cell = cell.min_w(CONTROL_W);
            }
            let cell = cell.child(t);
            grid = grid.child(if can {
                pickable(
                    k,
                    id,
                    on,
                    format!("surface-row-{}", p.offset.saturating_add(i)),
                    cell,
                    j == 0,
                )
            } else {
                cell
            });
        }
    }
    grid.key("surface-table")
}

fn tree(app: &App, k: &Tokens, nodes: &[Node], p: &Part) -> V {
    let can = p.select.is_some() || p.open.is_some();
    let view = &app.projects.pane.view;
    let collapsed = &view.collapsed;
    let mut c = col().key("surface-tree").role(Role::List);
    for s in visible_nodes(nodes, collapsed) {
        let n = &nodes[s.index];
        let on = can && view.selected.as_deref() == Some(n.id.as_str());
        let lead = if s.has_children {
            let id = n.id.clone();
            let shut = collapsed.contains(&n.id);
            controls::ghost(
                k,
                format!("surface-fold-{}", p.offset.saturating_add(s.index)),
                &format!("{} {}", if shut { "Expand" } else { "Collapse" }, n.label),
                "",
                false,
            )
            .size(CONTROL_H_SMALL, CONTROL_H_SMALL)
            .pad(SPACE_0)
            .shrink(0.0)
            .on_press(move |app: &mut App| collapse(app, &id))
            .child(sign(
                if shut {
                    Glyph::ChevronRight
                } else {
                    Glyph::ChevronDown
                },
                SIZE_SMALL,
                k.fg_muted,
            ))
        } else {
            el().w(CONTROL_H_SMALL).shrink(0.0)
        };
        let line = row()
            .gap(SPACE_1)
            .align(Align::Center)
            .min_h(CONTROL_H)
            .pad_edges(weft::Edges {
                top: 0.0,
                right: SPACE_2,
                bottom: 0.0,
                left: SPACE_2 + n.depth.min(64) as f32 * SPACE_4,
            })
            .child(lead)
            .child(words(&n.label, SIZE_UI, LEADING, k.fg).w(0.0).grow(1.0));
        c = c.child(if can {
            pickable(
                k,
                &n.id,
                on,
                format!("surface-row-{}", p.offset.saturating_add(s.index)),
                line,
                true,
            )
        } else {
            line
        });
    }
    c
}

fn code(app: &App, k: &Tokens, lines: &[String], p: &Part) -> V {
    let can = p.select.is_some() || p.open.is_some();
    let selected = app.projects.pane.view.selected.as_deref();
    let width = 4.0 * SIZE_UI * crate::changes::MONO_ADVANCE;
    let mut c = col().key("surface-code").pad_xy(0.0, SPACE_1);
    for (i, line) in lines.iter().enumerate() {
        // A line is chosen by its number, as a person reads it.
        let no = p.offset.saturating_add(i).saturating_add(1).to_string();
        let on = can && selected == Some(no.as_str());
        let r = row()
            .min_h(LEADING)
            .pad_edges(weft::Edges {
                top: 0.0,
                right: SPACE_3,
                bottom: 0.0,
                left: 0.0,
            })
            .child(
                row()
                    .w(width + SPACE_3)
                    .shrink(0.0)
                    .justify(weft::Justify::End)
                    .pad_edges(weft::Edges {
                        top: 0.0,
                        right: SPACE_3,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .child(mono(&no, SIZE_UI, LEADING, k.fg_muted)),
            )
            .child(mono(line, SIZE_UI, LEADING, k.fg).w(0.0).grow(1.0));
        c = c.child(if can {
            pickable(
                k,
                &no,
                on,
                format!("surface-row-{}", p.offset.saturating_add(i)),
                r,
                true,
            )
        } else {
            r
        });
    }
    c
}

fn severity_style(severity: &str, k: &Tokens) -> (&'static str, Color, Color, Color) {
    match severity.to_ascii_lowercase().as_str() {
        "error" | "danger" | "critical" => ("Error", k.danger.with_alpha(0.14), k.danger, k.danger),
        "warn" | "warning" => ("Warning", k.warn_soft, k.warn, k.warn),
        "success" | "ok" => ("Done", k.diff_add, k.fg, k.ink),
        _ => ("Notice", k.bg_soft_2, k.fg_muted, k.ink),
    }
}

fn status_style(status: &str, k: &Tokens) -> (Color, Color) {
    match status.to_ascii_lowercase().as_str() {
        "error" | "failed" | "danger" => (k.danger.with_alpha(0.14), k.danger),
        "warn" | "warning" | "waiting" | "paused" => (k.warn_soft, k.warn),
        "done" | "ok" | "ready" | "running" => (k.diff_add, k.fg),
        _ => (k.bg_soft_2, k.fg_muted),
    }
}

fn notice_card(
    k: &Tokens,
    severity: &str,
    title: &str,
    body: &str,
    metrics: &[(String, String)],
) -> V {
    let (sev_label, pill_fill, pill_ink, bar_ink) = severity_style(severity, k);
    let pill = row()
        .key("surface-notice-severity")
        .shrink(0.0)
        .pad_xy(SPACE_2, SPACE_0)
        .radius(RADIUS_PILL)
        .fill(pill_fill)
        .child(
            text(sev_label)
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .weight(WEIGHT_STRONG)
                .color(pill_ink),
        );
    let mut head = row()
        .key("surface-notice-head")
        .gap(SPACE_2)
        .align(Align::Center)
        .child(pill);
    if !title.is_empty() {
        head = head.child(
            words(title, SIZE_HEAD, LEADING_HEAD, k.fg)
                .weight(WEIGHT_STRONG)
                .role(Role::Heading)
                .w(0.0)
                .grow(1.0),
        );
    }
    let mut card_shadows = shadow_1(k.scheme);
    card_shadows.push(Shadow::inset(3.0, 0.0, 0.0, 0.0, bar_ink));
    let mut card = col()
        .key("surface-notice-card")
        .gap(SPACE_3)
        .pad(SPACE_4)
        .radius(RADIUS_L)
        .fill(k.bg_raised)
        .shadows(card_shadows)
        .child(head);
    if !body.is_empty() {
        card = card.child(words(body, SIZE_UI, LEADING, k.fg).key("surface-notice-body"));
    }
    if !metrics.is_empty() {
        let mut strip = wrap_row()
            .key("surface-notice-metrics")
            .gap(SPACE_2)
            .line_gap(SPACE_2);
        for (i, (label, value)) in metrics.iter().enumerate() {
            strip = strip.child(
                col()
                    .key(format!("surface-notice-metric-{i}"))
                    .gap(SPACE_0)
                    .pad_xy(SPACE_3, SPACE_2)
                    .radius(RADIUS_M)
                    .fill(k.bg_soft)
                    .child(
                        text(label.clone())
                            .font_size(SIZE_SMALL)
                            .line_height(LEADING_SMALL)
                            .color(k.fg_muted),
                    )
                    .child(
                        text(value.clone())
                            .font_size(SIZE_UI)
                            .line_height(LEADING)
                            .weight(WEIGHT_STRONG)
                            .color(k.fg),
                    ),
            );
        }
        card = card.child(strip);
    }
    col()
        .key("surface-notice")
        .pad(SPACE_4)
        .gap(SPACE_3)
        .child(card)
}

fn inline_code_spans(line: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut in_code = false;
    for part in line.split('`') {
        if !part.is_empty() {
            let s = span(part.to_owned());
            spans.push(if in_code { s.mono() } else { s });
        }
        in_code = !in_code;
    }
    if spans.is_empty() {
        spans.push(span(line.to_owned()));
    }
    spans
}

fn frame_markdown(k: &Tokens, body: &str) -> V {
    let mut out = col().gap(SPACE_1);
    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(heading) = line
            .strip_prefix("### ")
            .or_else(|| line.strip_prefix("## "))
            .or_else(|| line.strip_prefix("# "))
        {
            out = out.child(
                words(heading, SIZE_UI, LEADING, k.fg)
                    .weight(WEIGHT_STRONG)
                    .role(Role::Heading),
            );
        } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            out = out.child(
                row()
                    .gap(SPACE_2)
                    .align(Align::Center)
                    .child(
                        el().size(4.0, 4.0)
                            .shrink(0.0)
                            .radius(RADIUS_PILL)
                            .fill(k.fg_muted),
                    )
                    .child(
                        rich(inline_code_spans(item))
                            .font_size(SIZE_UI)
                            .line_height(LEADING)
                            .color(k.fg)
                            .w(0.0)
                            .grow(1.0),
                    ),
            );
        } else {
            out = out.child(
                rich(inline_code_spans(line))
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.fg),
            );
        }
    }
    out
}

fn frame_section_view(k: &Tokens, index: usize, section: &FrameSection) -> V {
    let mut card = col()
        .key(format!("surface-frame-section-{index}"))
        .gap(SPACE_2)
        .pad(SPACE_3)
        .radius(RADIUS_M)
        .fill(k.bg_raised)
        .shadows(shadow_0(k.scheme));
    match section {
        FrameSection::KeyValue { heading, entries } => {
            if let Some(h) = heading {
                card = card.child(
                    words(h.as_str(), SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                        .weight(WEIGHT_STRONG)
                        .role(Role::Heading),
                );
            }
            for (key_label, val) in entries {
                card = card.child(
                    row()
                        .gap(SPACE_3)
                        .align(Align::Center)
                        .justify(Justify::SpaceBetween)
                        .pad_xy(0.0, SPACE_0)
                        .child(words(key_label.as_str(), SIZE_UI, LEADING, k.fg_muted).shrink(0.0))
                        .child(words(val.as_str(), SIZE_UI, LEADING, k.fg).weight(500)),
                );
            }
        }
        FrameSection::List { heading, items } => {
            if let Some(h) = heading {
                card = card.child(
                    words(h.as_str(), SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                        .weight(WEIGHT_STRONG)
                        .role(Role::Heading),
                );
            }
            let mut list = col().role(Role::List).gap(SPACE_1);
            for item in items {
                list = list.child(
                    row()
                        .gap(SPACE_2)
                        .align(Align::Center)
                        .child(
                            el().size(4.0, 4.0)
                                .shrink(0.0)
                                .radius(RADIUS_PILL)
                                .fill(k.fg_muted),
                        )
                        .child(
                            words(item.as_str(), SIZE_UI, LEADING, k.fg)
                                .w(0.0)
                                .grow(1.0),
                        ),
                );
            }
            card = card.child(list);
        }
        FrameSection::Progress { label, value, max } => {
            let ratio = if max.is_finite() && value.is_finite() && *max > 0.0 {
                (*value / *max).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let pct = (ratio * 100.0).round() as u32;
            let mut track = row()
                .w_full()
                .h(SPACE_1)
                .radius(RADIUS_PILL)
                .fill(k.bg_soft_2)
                .clip();
            if ratio > 0.0 {
                track = track.child(
                    el().h(SPACE_1)
                        .w(0.0)
                        .grow(ratio)
                        .radius(RADIUS_PILL)
                        .fill(k.ink),
                );
            }
            if ratio < 1.0 {
                track = track.child(el().h(SPACE_1).w(0.0).grow(1.0 - ratio));
            }
            card = card
                .child(
                    row()
                        .gap(SPACE_2)
                        .align(Align::Center)
                        .justify(Justify::SpaceBetween)
                        .child(
                            words(label.as_str(), SIZE_UI, LEADING, k.fg)
                                .w(0.0)
                                .grow(1.0),
                        )
                        .child(
                            words(format!("{pct}%"), SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                                .shrink(0.0),
                        ),
                )
                .child(track);
        }
        FrameSection::Markdown { heading, text } => {
            if let Some(h) = heading {
                card = card.child(
                    words(h.as_str(), SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                        .weight(WEIGHT_STRONG)
                        .role(Role::Heading),
                );
            }
            if !text.is_empty() {
                card = card.child(frame_markdown(k, text));
            }
        }
    }
    card
}

fn frame_surface(
    k: &Tokens,
    title: &str,
    subtitle: Option<&str>,
    status: Option<&str>,
    sections: &[FrameSection],
) -> V {
    let mut out = col().key("surface-frame").pad(SPACE_4).gap(SPACE_3);
    if !title.is_empty() || subtitle.is_some() || status.is_some() {
        let mut head_col = col().gap(SPACE_1);
        if !title.is_empty() || status.is_some() {
            let mut top = row()
                .key("surface-frame-head")
                .gap(SPACE_2)
                .align(Align::Center);
            if !title.is_empty() {
                top = top.child(
                    words(title, SIZE_HEAD, LEADING_HEAD, k.fg)
                        .weight(WEIGHT_STRONG)
                        .role(Role::Heading)
                        .w(0.0)
                        .grow(1.0),
                );
            }
            if let Some(status) = status {
                let (fill, ink) = status_style(status, k);
                top = top.child(
                    row()
                        .key("surface-frame-status")
                        .shrink(0.0)
                        .pad_xy(SPACE_2, SPACE_0)
                        .radius(RADIUS_PILL)
                        .fill(fill)
                        .child(
                            text(status.to_owned())
                                .font_size(SIZE_SMALL)
                                .line_height(LEADING_SMALL)
                                .weight(WEIGHT_STRONG)
                                .color(ink),
                        ),
                );
            }
            head_col = head_col.child(top);
        }
        if let Some(subtitle) = subtitle {
            head_col = head_col.child(
                words(subtitle, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
                    .key("surface-frame-subtitle"),
            );
        }
        out = out.child(head_col);
    }
    for (i, section) in sections.iter().enumerate() {
        out = out.child(frame_section_view(k, i, section));
    }
    out
}

/// The surface that is open, drawn as the pane's content.
pub fn view(cx: &Cx, app: &App, k: &Tokens) -> V {
    let Some(p) = part(app) else {
        let why = app.state.pages.error(READ);
        return match why {
            Some(why) => col()
                .key("surface")
                .align(Align::Center)
                .gap(SPACE_2)
                .pad_xy(SPACE_3, SPACE_5)
                .child(forms::error(k, why).key("surface-error"))
                .child(
                    forms::action(k, "surface-again", "Try again", Kind::Fill, false, true)
                        .on_press(|app: &mut App| reread(app)),
                ),
            None => note(k, "Loading…").key("surface-loading"),
        };
    };
    let mut c = col()
        .key("surface")
        .grow(1.0)
        .h(0.0)
        .child(tools(cx, app, k, &p));
    if let Some(why) = app.state.pages.error(READ) {
        c = c.child(
            forms::error(k, why)
                .key("surface-error")
                .pad_xy(0.0, SPACE_1),
        );
    }
    if let Some((ok, said)) = result(app) {
        c = c.child(
            if ok {
                words(said, SIZE_UI, LEADING, k.fg_muted)
            } else {
                words(said, SIZE_UI, LEADING, k.danger)
            }
            .key("surface-result")
            .role(Role::Status)
            .pad_xy(0.0, SPACE_1),
        );
    }
    let body = if p.total == 0 {
        col()
            .key("surface-nothing")
            .align(Align::Center)
            .gap(SPACE_2)
            .pad_xy(SPACE_3, SPACE_5)
            .child(words("Nothing here yet.", SIZE_UI, LEADING, k.fg_muted))
            .child(
                forms::action(
                    k,
                    "surface-read-again",
                    "Read again",
                    Kind::Fill,
                    true,
                    true,
                )
                .on_press(|app: &mut App| reread(app)),
            )
    } else {
        match &p.items {
            Items::Table { columns, rows } => table(app, k, columns, rows, &p),
            Items::Tree(nodes) => tree(app, k, nodes, &p),
            Items::Code { language, lines } => {
                code(app, k, lines, &p).label(if language.is_empty() {
                    "Code".to_owned()
                } else {
                    format!("Code, {language}")
                })
            }
            Items::Notice {
                severity,
                title,
                body,
                metrics,
            } => notice_card(k, severity, title, body, metrics),
            Items::Frame {
                title,
                subtitle,
                status,
                sections,
            } => frame_surface(k, title, subtitle.as_deref(), status.as_deref(), sections),
        }
    };
    c.child(
        col()
            .key("surface-body")
            .grow(1.0)
            .h(0.0)
            .scroll_y()
            .radius(RADIUS_M)
            .fill(k.bg_soft)
            .child(body),
    )
}

fn reread(app: &mut App) {
    if let Some((project, uri)) = shown(app) {
        read(app, &project, &uri);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn table(offset: usize, rows: usize, total: usize) -> Part {
        Part {
            offset,
            total,
            select: None,
            open: None,
            actions: Vec::new(),
            items: Items::Table {
                columns: vec!["A".to_owned()],
                rows: (0..rows)
                    .map(|i| (i.to_string(), vec!["x".to_owned()]))
                    .collect(),
            },
        }
    }

    fn node(id: &str, depth: usize) -> Node {
        Node {
            id: id.to_owned(),
            label: id.to_owned(),
            depth,
        }
    }

    #[test]
    fn a_part_says_which_items_of_the_whole_it_has() {
        assert_eq!(table(100, 100, 1200).range(), "101 to 200 of 1200");
        assert_eq!(table(0, 3, 3).range(), "1 to 3 of 3");
        assert_eq!(table(0, 0, 0).range(), "Nothing here");
    }

    #[test]
    fn next_and_previous_parts_begin_where_the_items_say() {
        assert_eq!(table(0, 100, 250).next_offset(), Some(100));
        assert_eq!(table(200, 50, 250).next_offset(), None);
        assert_eq!(table(0, 100, 100).next_offset(), None);
        assert_eq!(table(0, 100, 250).prev_offset(), None);
        assert_eq!(table(100, 100, 250).prev_offset(), Some(0));
        // A part that the program made another size: the step back is one part, never below 0.
        assert_eq!(table(30, 50, 250).prev_offset(), Some(0));
        assert_eq!(table(300, 50, 450).prev_offset(), Some(200));
    }

    #[test]
    fn content_that_shrank_under_the_part_that_was_open_is_looked_for_in_its_last_part() {
        assert_eq!(table(300, 0, 120).clamp_offset(), 100);
        assert_eq!(table(300, 0, 100).clamp_offset(), 0);
        assert_eq!(table(300, 0, 0).clamp_offset(), 0);
        assert_eq!(table(100, 20, 120).clamp_offset(), 100);
        assert_eq!(table(0, 0, 0).clamp_offset(), 0);
    }

    #[test]
    fn nodes_under_a_collapsed_node_do_not_show() {
        let nodes = [
            node("a", 0),
            node("a1", 1),
            node("a1x", 2),
            node("a2", 1),
            node("b", 0),
            node("b1", 1),
        ];
        let shown = |collapsed: &[&str]| -> Vec<(usize, bool)> {
            let set: HashSet<String> = collapsed.iter().map(|s| (*s).to_owned()).collect();
            visible_nodes(&nodes, &set)
                .iter()
                .map(|s| (s.index, s.has_children))
                .collect()
        };
        assert_eq!(
            shown(&[]),
            [
                (0, true),
                (1, true),
                (2, false),
                (3, false),
                (4, true),
                (5, false)
            ]
        );
        assert_eq!(shown(&["a"]), [(0, true), (4, true), (5, false)]);
        assert_eq!(
            shown(&["a1"]),
            [(0, true), (1, true), (3, false), (4, true), (5, false)]
        );
        assert_eq!(shown(&["b", "a"]), [(0, true), (4, true)]);
    }

    #[test]
    fn a_part_is_read_from_what_the_service_says() {
        let v = json!({"kind": "tree", "offset": 0, "total": 2, "select": "pick", "actions": [
            {"tool": "add", "label": "Add", "input": true}],
            "nodes": [{"id": "a", "label": "A", "depth": 0}, {"id": "b", "label": "B", "depth": 1}]});
        let p = Part::from_value(&v).expect("a part");
        assert_eq!(p.select.as_deref(), Some("pick"));
        assert!(p.actions[0].input);
        assert_eq!(p.count(), 2);
        assert!(Part::from_value(&json!({"kind": "other"})).is_none());
    }

    #[test]
    fn part_offset_helpers_do_not_overflow_at_usize_max() {
        let p = table(usize::MAX, 2, usize::MAX);
        assert_eq!(
            p.range(),
            format!("{} to {} of {}", usize::MAX, usize::MAX, usize::MAX)
        );
        assert_eq!(p.next_offset(), None);
        assert_eq!(p.prev_offset(), Some(usize::MAX - PART));
        assert_eq!(p.clamp_offset(), usize::MAX);

        let near = table(usize::MAX - 1, 5, usize::MAX);
        assert_eq!(
            near.range(),
            format!("{} to {} of {}", usize::MAX, usize::MAX, usize::MAX)
        );
        assert_eq!(near.next_offset(), None);
    }

    #[test]
    fn visible_nodes_handles_usize_max_depth_without_sentinel_collision() {
        let nodes = [
            node("root", 0),
            node("deep1", usize::MAX),
            node("deep2", usize::MAX),
            node("sibling", 0),
        ];
        let mut collapsed = HashSet::new();
        collapsed.insert("root".to_owned());
        let shown: Vec<usize> = visible_nodes(&nodes, &collapsed)
            .into_iter()
            .map(|s| s.index)
            .collect();
        assert_eq!(shown, [0, 3]);

        let mut collapsed_deep = HashSet::new();
        collapsed_deep.insert("deep1".to_owned());
        let shown_deep: Vec<usize> = visible_nodes(&nodes, &collapsed_deep)
            .into_iter()
            .map(|s| s.index)
            .collect();
        assert_eq!(shown_deep, [0, 1, 2, 3]);
    }

    #[test]
    fn kind_names_cover_notice_frame_and_existing_surfaces() {
        assert_eq!(kind_name("table"), "Table");
        assert_eq!(kind_name("tree"), "Tree");
        assert_eq!(kind_name("code"), "Code");
        assert_eq!(kind_name("notice"), "Notice");
        assert_eq!(kind_name("frame"), "Frame");
    }

    #[test]
    fn notice_part_parses_and_renders_without_panicking() {
        let v = json!({
            "kind": "notice",
            "severity": "warning",
            "title": "Build slowed down",
            "body": "Cache hit rate fell under 50%.",
            "metrics": [
                {"label": "Hit rate", "value": "42%"},
                {"label": "Duration", "value": "3m 12s"}
            ],
            "actions": [
                {"tool": "warm_cache", "label": "Warm cache", "input": false}
            ]
        });
        let p = Part::from_value(&v).expect("notice part");
        assert_eq!(p.total, 1);
        assert_eq!(p.count(), 1);
        assert_eq!(p.prev_offset(), None);
        assert_eq!(p.next_offset(), None);
        assert_eq!(p.actions.len(), 1);
        assert_eq!(p.actions[0].tool, "warm_cache");
        let Items::Notice {
            severity,
            title,
            body,
            metrics,
        } = &p.items
        else {
            panic!("expected Items::Notice");
        };
        assert_eq!(severity, "warning");
        assert_eq!(title, "Build slowed down");
        assert_eq!(body, "Cache hit rate fell under 50%.");
        assert_eq!(
            metrics.as_slice(),
            [
                ("Hit rate".to_owned(), "42%".to_owned()),
                ("Duration".to_owned(), "3m 12s".to_owned()),
            ]
        );
        for scheme in [weft::Scheme::Light, weft::Scheme::Dark] {
            let k = Tokens::of(scheme);
            let _ = notice_card(&k, severity, title, body, metrics);
        }
    }

    #[test]
    fn frame_part_parses_sections_and_renders_without_panicking() {
        let v = json!({
            "kind": "frame",
            "title": "Orchard harvest",
            "subtitle": "Updated from the field sensors",
            "status": "Running",
            "sections": [
                {
                    "kind": "key_value",
                    "heading": "Summary",
                    "entries": [
                        {"label": "Plots", "value": 4},
                        {"label": "Ready", "value": "3 of 4"}
                    ]
                },
                {
                    "kind": "list",
                    "heading": "Next steps",
                    "items": ["Pick north plums", "Check gate latch"]
                },
                {
                    "kind": "progress",
                    "label": "Baskets filled",
                    "value": 18,
                    "max": 24
                },
                {
                    "kind": "markdown",
                    "heading": "Notes",
                    "text": "# Frost watch\n- Cover `south` beds\nCalm winds tonight."
                },
                {
                    "kind": "unknown_future_section",
                    "text": "ignored"
                }
            ]
        });
        let p = Part::from_value(&v).expect("frame part");
        assert_eq!(p.total, 4);
        assert_eq!(p.count(), 4);
        let Items::Frame {
            title,
            subtitle,
            status,
            sections,
        } = &p.items
        else {
            panic!("expected Items::Frame");
        };
        assert_eq!(title, "Orchard harvest");
        assert_eq!(subtitle.as_deref(), Some("Updated from the field sensors"));
        assert_eq!(status.as_deref(), Some("Running"));
        assert_eq!(sections.len(), 4);
        assert!(matches!(sections[0], FrameSection::KeyValue { .. }));
        assert!(matches!(sections[1], FrameSection::List { .. }));
        assert!(matches!(
            sections[2],
            FrameSection::Progress {
                value,
                max,
                ..
            } if (value - 18.0).abs() < f64::EPSILON && (max - 24.0).abs() < f64::EPSILON
        ));
        assert!(matches!(sections[3], FrameSection::Markdown { .. }));
        for scheme in [weft::Scheme::Light, weft::Scheme::Dark] {
            let k = Tokens::of(scheme);
            let _ = frame_surface(&k, title, subtitle.as_deref(), status.as_deref(), sections);
        }
    }

    #[test]
    fn notice_and_frame_bound_overlong_fields() {
        let huge = "a".repeat(MAX_FIELD_CHARS + 50);
        let v = json!({
            "kind": "notice",
            "title": huge,
            "body": "ok"
        });
        let p = Part::from_value(&v).expect("notice");
        let Items::Notice { title, .. } = p.items else {
            panic!("expected notice");
        };
        assert_eq!(title.chars().count(), MAX_FIELD_CHARS + 1);
        assert!(title.ends_with('…'));
    }
}
