//! The Workplaces page of Add-ons: what is installed and which projects have each on; find one in
//! the catalog or in a folder, and install it in one step (`Workplaces.tsx`, `workplaces.ts`).

use crate::addons::{self, Flow, by_line, made_by, size_text, summary_text};
use crate::app::App;
use crate::catalog::{self, Action};
use crate::forms::{self, Kind};
use crate::resource::Resource;
use crate::sheet::{self, Content, Item, Step, Who};
use crate::state::Project;
use crate::tokens::*;
use serde_json::{Value, json};
use weft::{Cx, El, MenuItem, rich, span};

type V = El<App>;

/// Where the outcome of what a row does is kept.
const ACT: &str = "addons:workplaces:act";
/// Where the installed workplaces are kept.
const LIST: &str = "addons:workplaces:list";
/// What the panel that picks a folder with a workplace in it is asked for (`App::file_chosen`).
pub const FOLDER_PANEL: &str = "workplaces-folder";

#[derive(Debug, Default)]
pub struct Page {
    pub catalog: catalog::State,
    /// A preview that was asked for and has not come: the sheet opens when it does.
    looking: Option<Looking>,
    /// Why the last preview was refused.
    look_error: Option<String>,
    serial: u64,
}

#[derive(Debug)]
struct Looking {
    key: String,
    /// The entry of the catalog it is for; none: a folder.
    entry: Option<Value>,
    path: String,
}

/// A workplace's manifest, as far as the page uses it.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    /// A claim in the manifest, never checked.
    pub author: Option<String>,
    pub program: Vec<String>,
    pub folders: Vec<String>,
    pub hosts: Vec<String>,
    pub commands: Vec<String>,
    /// How many files it downloads.
    pub downloads: usize,
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}

impl Manifest {
    fn from_value(v: &Value) -> Option<Manifest> {
        let mut program = vec![v["program"]["command"].as_str()?.to_owned()];
        program.extend(strings(&v["program"]["args"]));
        Some(Manifest {
            name: v["name"].as_str()?.to_owned(),
            version: v["version"].as_str().unwrap_or_default().to_owned(),
            description: v["description"].as_str().map(str::to_owned),
            author: v["author"].as_str().map(str::to_owned),
            program,
            folders: strings(&v["needs"]["folders"]),
            hosts: strings(&v["needs"]["hosts"]),
            commands: strings(&v["needs"]["commands"]),
            downloads: v["downloads"].as_array().map_or(0, Vec::len),
        })
    }

    /// What it needs, one line per kind, as the person is shown it before switching it on.
    pub fn needs(&self) -> Vec<String> {
        addons::needs(&[
            ("Folders", &self.folders),
            ("Network hosts", &self.hosts),
            ("Commands", &self.commands),
        ])
    }
}

/// An installed workplace (`Workplace` in `types.ts`).
#[derive(Debug, Clone, PartialEq)]
pub struct Workplace {
    pub name: String,
    pub version: String,
    pub manifest: Option<Manifest>,
    pub skills: Vec<String>,
    pub roles: Vec<String>,
    /// The files are not what was approved.
    pub changed: bool,
    pub error: Option<String>,
    /// Ids of the projects that have it on.
    pub used_by: Vec<String>,
    /// SHA-256 of the catalog's archive it was installed from.
    pub archive: Option<String>,
}

impl Workplace {
    pub fn from_value(v: &Value) -> Option<Workplace> {
        Some(Workplace {
            name: v["name"].as_str()?.to_owned(),
            version: v["version"].as_str().unwrap_or_default().to_owned(),
            manifest: Manifest::from_value(&v["manifest"]),
            skills: v["skills"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s["name"].as_str().map(str::to_owned))
                .collect(),
            roles: strings(&v["roles"]),
            changed: v["changed"].as_bool().unwrap_or(false),
            error: v["error"].as_str().map(str::to_owned),
            used_by: strings(&v["usedBy"]),
            archive: v["archive"].as_str().map(str::to_owned),
        })
    }

    pub fn needs(&self) -> Vec<String> {
        match &self.manifest {
            Some(m) => m.needs(),
            None => vec!["Nothing beyond its own folder.".to_owned()],
        }
    }

    /// Why it cannot be switched on now, if it cannot.
    pub fn unusable(&self) -> Option<String> {
        if let Some(why) = &self.error {
            return Some(why.clone());
        }
        self.changed
            .then(|| "its files changed since they were approved".to_owned())
    }
}

/// What `preview_workplace` says of a folder, and what `preview_catalog` adds of an entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub manifest: Manifest,
    pub download_bytes: u64,
    pub hosts: Vec<String>,
    /// The entry of the catalog: its version, the archive it pins and its claim of an author.
    pub entry: Option<(String, String, Option<String>)>,
    /// What an install or an update newly needs: folders, hosts, commands, downloads.
    pub newly: Option<[Vec<String>; 4]>,
}

impl Preview {
    fn from_value(v: &Value) -> Option<Preview> {
        let newly = v["newly"].is_object().then(|| {
            let n = &v["newly"];
            let downloads = n["downloads"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|d| {
                    format!(
                        "{} ({})",
                        d["dest"].as_str().unwrap_or_default(),
                        size_text(d["size"].as_u64().unwrap_or(0))
                    )
                })
                .collect();
            [
                strings(&n["folders"]),
                strings(&n["hosts"]),
                strings(&n["commands"]),
                downloads,
            ]
        });
        Some(Preview {
            manifest: Manifest::from_value(&v["manifest"])?,
            download_bytes: v["downloadBytes"].as_u64().unwrap_or(0),
            hosts: strings(&v["hosts"]),
            entry: v["entry"].is_object().then(|| {
                (
                    v["entry"]["version"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    v["entry"]["sha256"].as_str().unwrap_or_default().to_owned(),
                    v["entry"]["author"].as_str().map(str::to_owned),
                )
            }),
            newly,
        })
    }

    /// What the person agrees to before the downloads start, or none if it has none.
    pub fn download_text(&self) -> Option<String> {
        let n = self.manifest.downloads;
        (n > 0).then(|| {
            format!(
                "Installing {} downloads {}, {} in all, from {}.",
                self.manifest.name,
                if n == 1 {
                    "1 file".to_owned()
                } else {
                    format!("{n} files")
                },
                size_text(self.download_bytes),
                self.hosts.join(", ")
            )
        })
    }
}

/// What an install or update from the catalog newly needs, one line per kind.
pub fn newly_lines(newly: &[Vec<String>; 4]) -> Vec<String> {
    let lines: Vec<String> = ["Folders", "Network hosts", "Commands", "Downloads"]
        .into_iter()
        .zip(newly)
        .filter(|(_, items)| !items.is_empty())
        .map(|(what, items)| format!("{what}: {}", items.join(", ")))
        .collect();
    if lines.is_empty() {
        vec!["Nothing it did not need already.".to_owned()]
    } else {
        lines
    }
}

/// How far the downloads are, for the progress line.
pub fn progress_text(done: u64, total: u64) -> String {
    format!(
        "Downloading {} of {} ({}%)",
        size_text(done),
        size_text(total),
        (done as f64 / total.max(1) as f64 * 100.0).floor()
    )
}

/// What opened the sheet.
#[derive(Debug, Clone)]
pub enum Ask {
    /// Install from a folder.
    Folder {
        path: String,
        preview: Preview,
    },
    /// Install, or update, an entry of the catalog.
    Catalog {
        entry: Value,
        preview: Preview,
    },
    /// Switch an installed workplace on in a project.
    SwitchOn {
        workplace: String,
        project: String,
    },
    Remove {
        name: String,
    },
}

/// The page is shown: what it needs is asked for (`State::watch`, keys start `addons:`).
pub fn enter(app: &mut App) -> Vec<String> {
    app.watch(Resource::new(
        LIST,
        "list_workplaces",
        json!({}),
        &["workplaces_changed", "projects_changed"],
    ));
    Vec::new()
}

fn installed(app: &App) -> Vec<Workplace> {
    app.state
        .pages
        .get(LIST)
        .and_then(|v| v["workplaces"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Workplace::from_value)
        .collect()
}

fn project<'a>(app: &'a App, id: &str) -> Option<&'a Project> {
    app.state.projects.iter().find(|p| p.id == id)
}

fn project_name(app: &App, id: &str) -> String {
    project(app, id).map_or_else(|| id.to_owned(), |p| p.name.clone())
}

/// What `set_project` takes: the project as it is, with the workplace it has on.
fn project_json(p: &Project, workplace: Option<&str>) -> Value {
    let mut v = json!({"id": p.id, "name": p.name, "folder": p.folder, "bots": p.bots});
    if let Some(lead) = &p.lead {
        v["lead"] = json!(lead);
    }
    if let Some(text) = &p.instructions {
        v["instructions"] = json!(text);
    }
    if let Some(hosts) = &p.hosts {
        v["hosts"] = json!(hosts);
    }
    if let Some(c) = &p.connector {
        v["connector"] = json!({"name": c.name, "command": c.command, "args": c.args});
    }
    if let Some(w) = workplace {
        v["workplace"] = json!(w);
    }
    v
}

/// Who may have a new workplace switched on at once: a project with a connector of its own cannot.
fn who(app: &App) -> Who {
    Who {
        legend: "Switch it on in",
        items: app
            .state
            .projects
            .iter()
            .map(|p| Item {
                id: p.id.clone(),
                bot: None,
                label: p.name.clone(),
                note: p.connector.is_some().then(|| {
                    "Has a connector of its own: a project has a workplace or a connector, not both"
                        .to_owned()
                }),
                off: p.connector.is_some(),
            })
            .collect(),
        ticked: Vec::new(),
        optional: true,
    }
}

/// Switches the workplace `name` on in each project ticked.
fn switching(app: &App, name: &str, ids: &[String]) -> Vec<Step> {
    ids.iter()
        .filter_map(|id| {
            let p = project(app, id)?;
            Some(Step {
                who: id.clone(),
                what: None,
                command: "set_project",
                fields: json!({"project": project_json(p, Some(name))}),
                then: vec![LIST.to_owned()],
            })
        })
        .collect()
}

/// Installs, once (a second try after a project failed does not install again), then switches it
/// on where ticked. The projects are read when the sheet is drawn, so each step has its own.
fn installing(app: &App, name: &str, install: (&'static str, Value)) -> sheet::Steps {
    let projects: Vec<(String, Value)> = app
        .state
        .projects
        .iter()
        .map(|p| (p.id.clone(), project_json(p, Some(name))))
        .collect();
    Box::new(move |ids, done| {
        let mut steps = Vec::new();
        if !done {
            steps.push(Step {
                who: String::new(),
                what: None,
                command: install.0,
                fields: install.1.clone(),
                then: vec![LIST.to_owned()],
            });
        }
        for id in ids {
            if let Some((_, p)) = projects.iter().find(|(pid, _)| pid == id) {
                steps.push(Step {
                    who: id.clone(),
                    what: None,
                    command: "set_project",
                    fields: json!({"project": p}),
                    then: vec![LIST.to_owned()],
                });
            }
        }
        steps
    })
}

/// A sheet with none of the fields the install ones have.
#[allow(clippy::too_many_arguments)]
pub(crate) fn content(
    title: String,
    about: Option<String>,
    action: &str,
    danger: bool,
    may: Vec<String>,
    steps: sheet::Steps,
) -> Content {
    Content {
        title,
        about,
        maker: None,
        author: None,
        facts: Vec::new(),
        may,
        agree: None,
        fields: Vec::new(),
        who: None,
        action: action.to_owned(),
        danger,
        status: None,
        blocked: None,
        ready: true,
        steps,
    }
}

/// What the sheet of `ask` shows.
pub fn sheet(app: &App, _k: &Tokens, ask: &Ask) -> Option<Content> {
    let status = app
        .state
        .pages
        .progress
        .map(|(done, total)| progress_text(done, total));
    let mut c = match ask {
        Ask::Folder { path, preview } => {
            let m = &preview.manifest;
            let agree = preview.download_text();
            let mut c = content(
                format!("Install {} {}", m.name, m.version),
                m.description.clone(),
                "Install",
                false,
                m.needs(),
                installing(
                    app,
                    &m.name,
                    (
                        "install_workplace",
                        json!({"path": path, "download": agree.is_some()}),
                    ),
                ),
            );
            c.maker = Some(made_by::FOLDER.to_owned());
            c.author = m.author.clone();
            c.facts = vec![
                format!("Program: {}", m.program.join(" ")),
                "Installing one with the name of one that is installed replaces it, unless a project has it on.".to_owned(),
            ];
            c.agree = agree;
            c.who = Some(who(app));
            c
        }
        Ask::Catalog { entry, preview } => {
            let name = entry["name"].as_str().unwrap_or_default();
            let updating = entry["installedVersion"].as_str();
            let (version, sha256, listed_author) = preview.entry.clone().unwrap_or_default();
            let mut c = content(
                match updating {
                    Some(_) => format!("Update {name} to {version}"),
                    None => format!("Install {name} {version}"),
                },
                entry["description"].as_str().map(str::to_owned),
                if updating.is_some() {
                    "Update"
                } else {
                    "Install"
                },
                false,
                newly_lines(&preview.newly.clone().unwrap_or_default()),
                installing(
                    app,
                    name,
                    (
                        "install_catalog",
                        // The hash is the one shown: if the catalog changed meanwhile, the
                        // service refuses.
                        json!({"name": name, "sha256": sha256,
                            "download": preview.manifest.downloads > 0}),
                    ),
                ),
            );
            c.maker = Some(made_by::CATALOG.to_owned());
            // The archive's own file is what installs; the list's claim stands in when that has none.
            c.author = preview.manifest.author.clone().or(listed_author);
            c.facts = vec![format!(
                "Archive of {}, pinned by its hash",
                size_text(entry["size"].as_u64().unwrap_or(0))
            )];
            if let Some(now) = updating {
                c.facts.push(format!(
                    "Installed now: {now}. What follows is only what it newly needs."
                ));
            }
            c.agree = preview.download_text();
            c.who = updating.is_none().then(|| who(app));
            c
        }
        Ask::SwitchOn {
            workplace,
            project: id,
        } => {
            let w = installed(app).into_iter().find(|w| &w.name == workplace)?;
            let p = project(app, id)?;
            let name = w.name.clone();
            let steps = switching(app, &name, std::slice::from_ref(id));
            let mut steps = steps;
            // One step with nothing to tick: it fails as a whole.
            for s in &mut steps {
                s.who = String::new();
            }
            content(
                format!("Switch {} on in {}", w.name, p.name),
                Some("Its program runs as this project's connector and reaches only the network hosts it lists; its skills go to every bot of the project.".to_owned()),
                "Switch on",
                false,
                w.needs(),
                Box::new(move |_, _| {
                    steps
                        .iter()
                        .map(|s| Step {
                            who: String::new(),
                            what: None,
                            command: s.command,
                            fields: s.fields.clone(),
                            then: s.then.clone(),
                        })
                        .collect()
                }),
            )
        }
        Ask::Remove { name } => {
            let w = installed(app).into_iter().find(|w| &w.name == name)?;
            let using: Vec<String> = w.used_by.iter().map(|id| project_name(app, id)).collect();
            let force = !w.used_by.is_empty();
            let remove = name.clone();
            content(
                format!("Remove {name}"),
                Some(if force {
                    format!(
                        "{name} is on in {}. Removing it deletes its folder and switches it off there; what it kept for those projects stays.",
                        using.join(", ")
                    )
                } else {
                    format!("Removing {name} deletes its folder. What it kept for projects stays.")
                }),
                "Remove",
                true,
                Vec::new(),
                Box::new(move |_, _| {
                    vec![Step {
                        who: String::new(),
                        what: None,
                        command: "remove_workplace",
                        fields: json!({"name": remove, "force": force}),
                        then: vec![LIST.to_owned()],
                    }]
                }),
            )
        }
    };
    c.status = status;
    Some(c)
}

/// Asks to look at a workplace before it is installed; the sheet opens when the service has said.
fn look(app: &mut App, entry: Option<Value>, path: String) {
    app.workplaces.serial += 1;
    let key = format!("addons:workplaces:look:{}", app.workplaces.serial);
    let (command, fields) = match &entry {
        Some(e) => ("preview_catalog", json!({"name": e["name"]})),
        None => ("preview_workplace", json!({"path": path})),
    };
    app.workplaces.look_error = None;
    app.workplaces.looking = Some(Looking {
        key: key.clone(),
        entry,
        path,
    });
    app.read_now(&key, command, fields);
    // With no connection it is refused at once.
    opened(app);
}

/// The preview that is on its way is for nobody any more.
pub fn stop_looking(app: &mut App) {
    app.workplaces.looking = None;
}

/// A folder with a workplace in it was chosen in the panel: it is looked at before anything is
/// installed.
pub fn chosen(app: &mut App, folder: &std::path::Path) {
    look(app, None, folder.to_string_lossy().into_owned());
}

/// A preview that was asked for has come, or was refused.
pub fn opened(app: &mut App) {
    let Some(looking) = &app.workplaces.looking else {
        return;
    };
    if let Some(value) = app.state.pages.get(&looking.key) {
        let preview = Preview::from_value(value);
        let Some(looking) = app.workplaces.looking.take() else {
            return;
        };
        let Some(preview) = preview else {
            return;
        };
        let ask = match looking.entry {
            Some(entry) => Ask::Catalog { entry, preview },
            None => Ask::Folder {
                path: looking.path,
                preview,
            },
        };
        sheet::open(app, sheet::Ask::Workplace(ask));
    } else if let Some(why) = app.state.pages.error(&looking.key) {
        app.workplaces.look_error = Some(why.to_owned());
        app.workplaces.looking = None;
    }
}

/// What is installed changed (here or elsewhere): the catalog says which entries are installed or
/// have an update, so it is read again.
pub fn refresh_catalog(app: &mut App) {
    if app.addons.tab != addons::Tab::Workplaces {
        return;
    }
    let stamp = installed(app)
        .iter()
        .map(|w| {
            format!(
                "{} {} {}",
                w.name,
                w.version,
                w.archive.clone().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    catalog::refresh(app, stamp);
}

fn switch_off(app: &mut App, p: &str) {
    let Some(project) = project(app, p) else {
        return;
    };
    let fields = json!({"project": project_json(project, None)});
    app.run(ACT, "set_project", fields, &[LIST]);
}

/// `<small>Label: <code>…</code></small>`.
pub(crate) fn code_line(k: &Tokens, label: &str, code: &str) -> V {
    rich([
        span(format!("{label}: ")).color(k.fg_muted),
        span(code.to_owned())
            .mono()
            .color(k.fg)
            .background(k.bg_soft_2),
    ])
    .font_size(SIZE_SMALL)
    .line_height(LEADING_SMALL)
    .selectable()
}

fn tile(app: &App, cx: &Cx, k: &Tokens, w: &Workplace) -> V {
    let mut lines = vec![addons::small(
        k,
        &format!(
            "{}{}",
            w.version,
            w.manifest
                .as_ref()
                .and_then(|m| m.description.as_deref())
                .map_or(String::new(), |d| format!(", {d}"))
        ),
    )];
    if let Some(author) = w.manifest.as_ref().and_then(|m| m.author.as_deref()) {
        lines.push(addons::small(k, &by_line(author)));
    }
    if let Some(why) = &w.error {
        lines.push(addons::small_error(k, why));
    } else if w.changed {
        lines.push(addons::small_error(
            k,
            "Its files changed since they were approved, so it is off in every project until you approve it.",
        ));
    }
    let mut buttons = Vec::new();
    if w.changed {
        let name = w.name.clone();
        buttons.push(
            addons::button(
                k,
                format!("workplace-{}-approve", w.name),
                &format!("Approve the files of {} as they are", w.name),
                "Approve the files as they are",
            )
            .on_press(move |app: &mut App| {
                app.run(ACT, "approve_workplace", json!({"name": name}), &[LIST])
            }),
        );
    }
    let remove = w.name.clone();
    buttons.push(addons::row_menu(
        app,
        cx,
        k,
        &format!("workplace-{}", w.name),
        &w.name,
        vec![MenuItem::new("Remove…").on_press(move |app: &mut App| {
            sheet::open(
                app,
                sheet::Ask::Workplace(Ask::Remove {
                    name: remove.clone(),
                }),
            )
        })],
    ));
    let projects = &app.state.projects;
    let inside = addons::details(
        app,
        k,
        &format!("addons:workplaces:open:{}", w.name),
        &format!("On in {} of {} projects", w.used_by.len(), projects.len()),
        vec![summary_text(
            k,
            &format!("On in {} of {} projects", w.used_by.len(), projects.len()),
        )],
        || {
            let mut facts = Vec::new();
            if let Some(m) = &w.manifest {
                facts.push(code_line(k, "Program", &m.program.join(" ")));
            }
            facts.push(addons::small(
                k,
                &format!("Needs: {}", w.needs().join("; ")),
            ));
            if !w.skills.is_empty() {
                facts.push(addons::small(
                    k,
                    &format!("Skills: {}", w.skills.join(", ")),
                ));
            }
            if !w.roles.is_empty() {
                let stems: Vec<&str> = w
                    .roles
                    .iter()
                    .map(|r| r.rsplit('/').next().unwrap_or(r))
                    .collect();
                facts.push(addons::small(k, &format!("Roles: {}", stems.join(", "))));
            }
            if let Some(archive) = &w.archive {
                facts.push(
                    rich([
                        span("From the catalog, pinned to ").color(k.fg_muted),
                        span(archive.chars().take(12).collect::<String>())
                            .mono()
                            .color(k.fg)
                            .background(k.bg_soft_2),
                    ])
                    .font_size(SIZE_SMALL)
                    .line_height(LEADING_SMALL),
                );
            }
            let mut out = vec![addons::facts(facts)];
            if !projects.is_empty() {
                out.push(addons::inner_rows(
                    projects.iter().map(|p| project_line(k, w, p)).collect(),
                ));
            }
            out
        },
    );
    addons::tile(
        k,
        format!("workplace-{}", w.name),
        addons::tile_line(addons::what(k, &w.name, lines), buttons),
        vec![inside],
    )
}

/// A project that can have the workplace on: its switch, and why it cannot when it cannot.
fn project_line(k: &Tokens, w: &Workplace, p: &Project) -> V {
    let on = w.used_by.contains(&p.id);
    let blocked = !on && (w.unusable().is_some() || p.connector.is_some());
    let (workplace, id) = (w.name.clone(), p.id.clone());
    let mut parts = vec![addons::bot_switch(
        k,
        format!("workplace-{}-{}", w.name, p.id),
        &p.name,
        on,
        !blocked,
        move |app: &mut App| {
            if on {
                switch_off(app, &id);
            } else {
                sheet::open(
                    app,
                    sheet::Ask::Workplace(Ask::SwitchOn {
                        workplace: workplace.clone(),
                        project: id.clone(),
                    }),
                );
            }
        },
    )];
    if !on && p.connector.is_some() {
        parts.push(addons::inline(k, "Has a connector of its own"));
    }
    addons::inner_line(parts)
}

pub fn body(app: &App, cx: &Cx, k: &Tokens) -> V {
    let list = installed(app);
    let loading = app.state.pages.loading(LIST);
    let mut flow = Flow::new();
    addons::head(&mut flow, k, "Installed", Vec::new());
    if list.is_empty() {
        flow.p(addons::note(
            k,
            if loading {
                "Loading…"
            } else {
                "No workplaces installed. Find one in the catalog."
            },
        ));
    }
    flow.push(
        SPACE_2,
        SPACE_2,
        addons::rows(list.iter().map(|w| tile(app, cx, k, w)).collect()),
    );
    catalog::add(
        cx,
        &mut flow,
        app,
        k,
        ("workplaces", None),
        |e| {
            let installed = e["installedVersion"].as_str();
            let mut line = format!(
                "{}, {}",
                e["version"].as_str().unwrap_or_default(),
                size_text(e["size"].as_u64().unwrap_or(0))
            );
            if let Some(v) = installed {
                line += &format!(
                    ", installed: {v}{}",
                    if e["update"] == true {
                        ""
                    } else {
                        ", up to date"
                    }
                );
            }
            vec![addons::small(k, &line)]
        },
        |e| {
            let installed = e["installedVersion"].as_str();
            if installed.is_some() && e["update"] != true {
                return None;
            }
            let entry = e.clone();
            Some(Action {
                label: match installed {
                    Some(_) => format!("Update to {}…", e["version"].as_str().unwrap_or_default()),
                    None => "Install…".to_owned(),
                },
                run: Box::new(move |app: &mut App| look(app, Some(entry.clone()), String::new())),
            })
        },
    );
    addons::head(
        &mut flow,
        k,
        "From a folder",
        vec![
            forms::action(
                k,
                "workplaces-choose",
                "Choose folder…",
                Kind::Fill,
                true,
                true,
            )
            .on_press_with(|_: &mut App, act| {
                act.open_panel(
                    FOLDER_PANEL,
                    weft::OpenOptions::new()
                        .directories(true)
                        .title("Choose folder"),
                );
            }),
        ],
    );
    let code = |s: &str| {
        span(s.to_owned())
            .mono()
            .color(k.fg)
            .background(k.bg_soft_2)
    };
    flow.p(rich([
        span("A folder with a ").color(k.fg_muted),
        code("workplace.json"),
        span(" in it (").color(k.fg_muted),
        code("docs/workplaces.md"),
        span("). You see its size and hosts before anything is fetched.").color(k.fg_muted),
    ])
    .font_size(SIZE_UI)
    .line_height(LEADING));
    let failed = app
        .state
        .pages
        .saves
        .error(ACT)
        .map(str::to_owned)
        .or_else(|| app.workplaces.look_error.clone())
        .or_else(|| catalog::failure(app, "workplaces"))
        .or_else(|| app.state.pages.error(LIST).map(str::to_owned));
    if let Some(why) = failed {
        flow.p(addons::error_line(k, &why).key("addons-error"));
    }
    flow.col()
}
