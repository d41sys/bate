//! A project's Settings (`ProjectForm` and `DeleteProject` of `Projects.tsx`): one form with a
//! Save at its end, and below it the deleting, which asks first.
//!
//! What is typed is kept in `forms` under `psettings:…` until the project is left, and gives way to
//! a change made elsewhere (`sync`); the rest (the workplace's confirmation, the deleting that is
//! asked) is `Page`.

use crate::addons::Flow;
use crate::app::{App, Screen};
use crate::bot_settings_access::{HOSTS_HINT, host_lines};
use crate::bot_settings_rows::Place;
use crate::controls::{kit_cx_check, words};
use crate::forms::{self, Kind};
use crate::projects::{self, bot_label, wire};
use crate::resource::Resource;
use crate::state::{Bot, Project, ProjectConnector};
use crate::tokens::*;
use crate::workplaces::Workplace;
use serde_json::json;
use std::collections::VecDeque;
use weft::{Align, Cx, El, OpenOptions, col, rich, row, span};
use weft_kit::{Check, Checkbox};

type V = El<App>;

/// The workplaces the form offers.
const WORKPLACES: &str = "psettings:workplaces";
/// What the Save asks of the service.
pub const SAVE: &str = "psettings:save";
/// The folder the person is typing.
pub const FOLDER: &str = "psettings:folder";
/// What is typed of a project, and is sent whole.
const FIELDS: [&str; 8] = [
    "name",
    "folder",
    "instructions",
    "lead",
    "workplace",
    "hosts",
    "connector-name",
    "connector-line",
];
/// The request of the deleting that goes: the key under it is kept in the page. It is not the
/// page's own: the deleting goes on when the page is left.
const DELETE: &str = "delete-project";

/// What the page keeps beyond what is typed.
#[derive(Default)]
pub struct Page {
    /// The project as the page last looked at it.
    seen: Option<Project>,
    /// The person has read what the chosen workplace needs.
    confirmed: bool,
    /// Deleting is asked and not yet answered.
    asking: bool,
    with_bots: bool,
    /// Why the deleting did not go.
    error: String,
    job: Option<Delete>,
}

impl Page {
    fn open_delete(&mut self) {
        self.asking = true;
        self.with_bots = false;
        self.error.clear();
    }

    fn cancel_delete(&mut self) {
        if self.job.is_some() {
            return;
        }
        self.asking = false;
        self.with_bots = false;
        self.error.clear();
    }
}

/// The requests of a deleting, one after the other: the bots first, then the project, so that a bot
/// that cannot go leaves the project there to show why.
struct Delete {
    project: String,
    queue: VecDeque<(&'static str, serde_json::Value)>,
    /// The key of the request that is out, and whether it is the project's.
    out: Option<(String, bool)>,
    serial: u64,
}

/// What the screen asks for when it is shown.
pub fn enter(app: &mut App) -> Vec<String> {
    let Page {
        seen,
        job,
        with_bots,
        ..
    } = std::mem::take(&mut app.projects.settings);
    let asking = (job.as_ref()).is_some_and(|job| app.project.as_ref() == Some(&job.project));
    app.projects.settings = Page {
        seen,
        asking,
        with_bots: asking && with_bots,
        job,
        ..Page::default()
    };
    sync(app);
    app.watch(Resource::new(
        WORKPLACES,
        "list_workplaces",
        json!({}),
        &["workplaces_changed", "projects_changed"],
    ));
    Vec::new()
}

/// What was typed for what changed since the page last looked gives way to it, as in a bot's
/// Settings. Called when the page is shown and as the window takes in what the service said.
pub fn sync(app: &mut App) {
    let Some(now) = app.project().cloned() else {
        return;
    };
    let Some(before) = app.projects.settings.seen.replace(now.clone()) else {
        return;
    };
    let changed = [
        ("name", before.name != now.name),
        ("folder", before.folder != now.folder),
        ("instructions", before.instructions != now.instructions),
        ("lead", before.lead != now.lead),
        ("workplace", before.workplace != now.workplace),
        ("hosts", before.hosts != now.hosts),
        ("connector-name", before.connector != now.connector),
        ("connector-line", before.connector != now.connector),
    ];
    for (name, _) in changed.into_iter().filter(|(_, changed)| *changed) {
        app.forms.give_way(&key(name));
    }
}

fn workplaces(app: &App) -> Vec<Workplace> {
    app.state
        .pages
        .get(WORKPLACES)
        .and_then(|v| v["workplaces"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Workplace::from_value)
        .collect()
}

fn key(name: &str) -> String {
    format!("psettings:{name}")
}

/// A row of a group (`.setting`): its title and one small line, its control where `place` says.
fn setting(k: &Tokens, title: &str, hint: Option<V>, place: Place, control: V) -> V {
    let name = forms::named(
        words(title, SIZE_UI, LEADING, k.fg),
        hint.into_iter().collect(),
    );
    match place {
        Place::End => forms::beside(name.w(0.0).grow(1.0), forms::name_min_w(0), control),
        Place::Field => row()
            .gap(SPACE_4)
            .align(Align::Center)
            .child(name.shrink(0.0))
            .child(control.grow(1.0).w(0.0))
            .pad_xy(0.0, SPACE_2),
        Place::Under => col()
            .gap(SPACE_2)
            .pad_xy(0.0, SPACE_2)
            .child(name)
            .child(control),
    }
}

fn hint(k: &Tokens, s: &str) -> V {
    words(s, SIZE_SMALL, LEADING_SMALL, k.fg_muted)
}

/// `.find`: a box that takes the line, and its button.
fn find(box_: V, button: V) -> V {
    row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(box_.w(0.0).grow(1.0))
        .child(button)
}

/// A checkbox at the end of a row, powered by [`weft_kit::Checkbox`].
fn tick(k: &Tokens, key: &str, label: &str, on: bool, toggle: impl Fn(&mut App) + 'static) -> V {
    kit_cx_check(k, |cx| {
        Checkbox::new(key.to_owned(), label)
            .state(if on { Check::On } else { Check::Off })
            .hide_label()
            .on_change(move |app: &mut App, _, _| toggle(app))
            .build(cx)
    })
}

/// What the form is made again into: its fields as typed, else as the project has them.
struct Form<'a> {
    project: &'a Project,
    name: String,
    folder: String,
    instructions: Option<String>,
    lead: String,
    workplace: String,
    hosts: String,
    connector_name: String,
    line: String,
}

impl<'a> Form<'a> {
    fn of(app: &App, project: &'a Project) -> Form<'a> {
        let typed = |name: &str, saved: &str| app.forms.value(&key(name), saved).to_owned();
        let saved_line = project
            .connector
            .as_ref()
            .map(|c| {
                std::iter::once(c.command.as_str())
                    .chain(c.args.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        Form {
            project,
            name: typed("name", &project.name),
            folder: typed("folder", &project.folder),
            instructions: match app.forms.typed(&key("instructions")) {
                Some(t) => Some(t.to_owned()),
                None => project.instructions.clone(),
            },
            lead: typed("lead", project.lead.as_deref().unwrap_or_default()),
            workplace: typed(
                "workplace",
                project.workplace.as_deref().unwrap_or_default(),
            ),
            hosts: typed(
                "hosts",
                &project.hosts.clone().unwrap_or_default().join("\n"),
            ),
            connector_name: typed(
                "connector-name",
                project.connector.as_ref().map_or("", |c| c.name.as_str()),
            ),
            line: typed("connector-line", &saved_line),
        }
    }

    /// What `set_project` takes: the form's fields, the project's own bots, the hosts one a line.
    fn sent(&self) -> serde_json::Value {
        let line = self.line.trim();
        let connector = (!line.is_empty() && self.workplace.is_empty()).then(|| {
            let mut parts = line.split_whitespace();
            ProjectConnector {
                name: self.connector_name.clone(),
                command: parts.next().unwrap_or_default().to_owned(),
                args: parts.map(str::to_owned).collect(),
            }
        });
        wire(&Project {
            id: self.project.id.clone(),
            name: self.name.clone(),
            folder: self.folder.clone(),
            bots: self.project.bots.clone(),
            lead: Some(self.lead.clone()).filter(|l| !l.is_empty()),
            instructions: self.instructions.clone(),
            hosts: Some(
                host_lines(&self.hosts)
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            ),
            connector,
            workplace: Some(self.workplace.clone()).filter(|w| !w.is_empty()),
            connector_error: None,
        })
    }
}

fn save(app: &mut App, project: &Project) {
    let project = Form::of(app, project).sent();
    let fields = FIELDS.map(key);
    app.forms.send(&fields.each_ref().map(String::as_str));
    app.state.pages.saves.edit(SAVE);
    app.run(SAVE, "set_project", json!({"project": project}), &[]);
    app.projects.settings.confirmed = false;
}

/// The screen's body, under its header.
pub fn body(app: &App, cx: &Cx, k: &Tokens, project: &Project) -> V {
    let form = Form::of(app, project);
    let page = &app.projects.settings;
    let all = workplaces(app);
    let chosen = all.iter().find(|w| w.name == form.workplace);
    let switching_on = chosen.is_some_and(|w| project.workplace.as_deref() != Some(&w.name));
    let owned = project.clone();

    let mut project_rows = vec![
        setting(
            k,
            "Name",
            None,
            Place::Field,
            forms::field(app, k, &key("name"), "Name", &project.name)
                .max_len(80)
                .build(cx),
        ),
        setting(
            k,
            "Folder",
            None,
            Place::Under,
            find(
                forms::field(app, k, FOLDER, "Folder", &project.folder)
                    .placeholder("Pick one, or type its whole path")
                    .build(cx),
                forms::action(
                    k,
                    "psettings-choose-folder",
                    "Choose folder…",
                    Kind::Fill,
                    false,
                    true,
                )
                .on_press_with(|_, act| {
                    act.open_panel(
                        projects::SETTINGS_FOLDER_PANEL,
                        OpenOptions::new().directories(true).title("Choose folder"),
                    )
                }),
            ),
        ),
        setting(
            k,
            "Instructions for all its bots, after their own",
            None,
            Place::Under,
            forms::area(
                app,
                k,
                &key("instructions"),
                "Instructions",
                project.instructions.as_deref().unwrap_or_default(),
                6,
            )
            .max_len(8000)
            .build(cx),
        ),
    ];
    let leads: Vec<(String, String)> = std::iter::once((String::new(), "The first bot".to_owned()))
        .chain(
            project
                .bots
                .iter()
                .map(|id| (id.clone(), bot_label(app, id))),
        )
        .collect();
    let lead_options: Vec<(&str, &str)> = leads
        .iter()
        .map(|(v, l)| (v.as_str(), l.as_str()))
        .collect();
    project_rows.push(setting(
        k,
        "Lead, who gets a room message with no @name",
        None,
        Place::End,
        forms::row_select(
            app,
            cx,
            &key("lead"),
            "Lead",
            &lead_options,
            &form.lead,
            |app: &mut App, value| app.forms.set(&key("lead"), value),
        )
        .min_w(CONTROL_W),
    ));

    let network = vec![setting(
        k,
        "Hosts its bots with a network limit may also reach",
        Some(hint(k, HOSTS_HINT)),
        Place::Under,
        forms::area(app, k, &key("hosts"), "Hosts", &form.hosts, 3)
            .placeholder("example.com")
            .build(cx),
    )];

    let mut workplace = Vec::new();
    let choices: Vec<(String, String)> = std::iter::once((String::new(), "None".to_owned()))
        .chain(all.iter().map(|w| {
            let why = if w.unusable().is_some() {
                " (cannot be switched on now)"
            } else {
                ""
            };
            (w.name.clone(), format!("{} {}{why}", w.name, w.version))
        }))
        .collect();
    let options: Vec<(&str, &str)> = choices
        .iter()
        .map(|(v, l)| (v.as_str(), l.as_str()))
        .collect();
    // One that cannot be switched on now is listed and cannot be chosen, unless it is the project's.
    let unusable: Vec<&str> = all
        .iter()
        .filter(|w| w.unusable().is_some() && project.workplace.as_deref() != Some(&w.name))
        .map(|w| w.name.as_str())
        .collect();
    workplace.push(setting(
        k,
        "Workplace",
        (!form.workplace.is_empty()).then(|| {
            hint(
                k,
                "A project has a workplace or a connector of its own, not both.",
            )
        }),
        Place::End,
        forms::row_select_with_off(
            app,
            cx,
            &key("workplace"),
            "Workplace",
            &options,
            &unusable,
            &form.workplace,
            move |app: &mut App, value| {
                app.projects.settings.confirmed = false;
                app.forms.set(&key("workplace"), value);
            },
        )
        .min_w(CONTROL_W),
    ));
    if let Some(w) = chosen {
        workplace.push(
            words(
                format!(
                    "{} needs: {}. Its program runs as this project's connector and reaches only the network hosts listed above; its skills go to every bot of the project.",
                    w.name,
                    w.needs().join("; ")
                ),
                SIZE_SMALL,
                LEADING_SMALL,
                k.fg_muted,
            )
            .pad_xy(0.0, SPACE_2)
            .key("psettings-needs"),
        );
        if switching_on {
            let title = format!(
                "I have read what {} needs, and I switch it on for this project",
                w.name
            );
            workplace.push(setting(
                k,
                &title,
                None,
                Place::End,
                tick(
                    k,
                    "psettings-confirm",
                    &title,
                    page.confirmed,
                    |app: &mut App| {
                        app.projects.settings.confirmed = !app.projects.settings.confirmed;
                    },
                ),
            ));
        }
    }

    let own = !form.workplace.is_empty();
    let connector = vec![
        setting(
            k,
            "Name",
            None,
            Place::Field,
            forms::field(
                app,
                k,
                &key("connector-name"),
                "Name",
                project.connector.as_ref().map_or("", |c| c.name.as_str()),
            )
            .placeholder("notes")
            .max_len(40)
            .disabled(own).build(cx),
        ),
        setting(
            k,
            "Program and arguments",
            Some(
                rich([
                    span("Bate runs it once for the project, limited to the project's folder and a folder of its own, and every bot of the project gets its tools. It serves MCP over HTTP on the unix socket named in "),
                    span("BATE_MCP_SOCKET").mono().background(k.fill()),
                    span(". Arguments are split at spaces; leave it empty for no connector."),
                ])
                .font_size(SIZE_SMALL)
                .line_height(LEADING_SMALL)
                .color(k.fg_muted),
            ),
            Place::Under,
            forms::field(
                app,
                k,
                &key("connector-line"),
                "Program and arguments",
                &form.line,
            )
            .placeholder("python3 server.py")
            .disabled(own).build(cx),
        ),
    ];

    let enabled = !switching_on || page.confirmed;
    let error = match app.state.pages.saves.error(SAVE) {
        Some(why) => Some(why.to_owned()),
        None => app.state.pages.error(WORKPLACES).map(str::to_owned),
    };

    let mut flow = Flow::new();
    if let Some(why) = &project.connector_error {
        flow.p(forms::error(k, why).key("psettings-connector-error"));
    }
    flow.push(
        SPACE_5,
        0.0,
        forms::group(k, "project", "Project", project_rows),
    );
    flow.push(SPACE_5, 0.0, forms::group(k, "network", "Network", network));
    flow.push(
        SPACE_5,
        0.0,
        forms::group(k, "workplace", "Workplace", workplace),
    );
    flow.push(
        SPACE_5,
        0.0,
        forms::group(k, "connector", "Connector for all its bots", connector),
    );
    let save_project = owned.clone();
    flow.push(
        SPACE_4,
        0.0,
        forms::actions(vec![
            forms::action(k, "psettings-save", "Save", Kind::Primary, false, enabled)
                .on_press(move |app: &mut App| save(app, &save_project)),
        ]),
    );
    if let Some(error) = error {
        flow.p(forms::error(k, &error).key("psettings-error"));
    }
    flow.push(SPACE_5, 0.0, delete(app, k, project));
    crate::panel::page("psettings-page", flow.flush().col())
}

// ---- Deleting ----

/// The bots that are the project's, by what they say themselves (not by the project's list).
fn members<'a>(app: &'a App, project: &Project) -> Vec<&'a Bot> {
    app.state
        .bots
        .iter()
        .filter(|b| b.project.as_ref().is_some_and(|p| p.id == project.id))
        .collect()
}

fn delete(app: &App, k: &Tokens, project: &Project) -> V {
    let page = &app.projects.settings;
    let members = members(app, project);
    let one = members.len() == 1;
    let mut rows = Vec::new();
    if page.asking {
        rows.push(forms::paragraph(
            k,
            &format!("Delete {}? Its folder stays.", project.name),
        ));
        if !members.is_empty() {
            let labels: Vec<String> = members.iter().map(|b| bot_label(app, &b.id)).collect();
            let title = format!(
                "Also delete its {} ({}) and move {} to the Trash",
                if one {
                    "bot".to_owned()
                } else {
                    format!("{} bots", members.len())
                },
                labels.join(", "),
                if one { "its folder" } else { "their folders" }
            );
            rows.push(setting(
                k,
                &title,
                Some(hint(
                    k,
                    &format!(
                        "Left unticked, {} in no project.",
                        if one { "it stays" } else { "they stay" }
                    ),
                )),
                Place::End,
                tick(
                    k,
                    "psettings-delete-bots",
                    &title,
                    page.with_bots,
                    |app: &mut App| {
                        app.projects.settings.with_bots = !app.projects.settings.with_bots;
                    },
                ),
            ));
        }
        let (id, with_bots) = (project.id.clone(), page.with_bots);
        let ids: Vec<String> = members.iter().map(|b| b.id.clone()).collect();
        rows.push(
            forms::actions(vec![
                forms::action(
                    k,
                    "psettings-delete-cancel",
                    "Cancel",
                    Kind::Ghost,
                    false,
                    page.job.is_none(),
                )
                .on_press(|app: &mut App| {
                    app.projects.settings.cancel_delete();
                }),
                forms::action(
                    k,
                    "psettings-delete-go",
                    "Delete",
                    Kind::Danger,
                    false,
                    page.job.is_none(),
                )
                .on_press(move |app: &mut App| {
                    remove(app, &id, if with_bots { &ids } else { &[] })
                }),
            ])
            .pad_xy(0.0, SPACE_2),
        );
    } else {
        rows.push(setting(
            k,
            "Delete this project",
            Some(hint(k, "Its folder stays.")),
            Place::End,
            forms::action(
                k,
                "psettings-delete",
                "Delete this project…",
                Kind::Danger,
                false,
                true,
            )
            .on_press(|app: &mut App| {
                app.projects.settings.open_delete();
            }),
        ));
    }
    if !page.error.is_empty() {
        rows.push(forms::error(k, &page.error).key("psettings-delete-error"));
    }
    forms::group(k, "delete", "Delete", rows)
}

/// Delete is pressed: the bots to delete first, then the project.
fn remove(app: &mut App, project: &str, bots: &[String]) {
    let mut queue: VecDeque<(&'static str, serde_json::Value)> = bots
        .iter()
        .map(|b| ("delete_bot", json!({"bot": b})))
        .collect();
    queue.push_back(("delete_project", json!({"projectId": project})));
    app.projects.settings.error.clear();
    app.projects.settings.job = Some(Delete {
        project: project.to_owned(),
        queue,
        out: None,
        serial: 0,
    });
    advance(app);
}

/// Takes the deleting as far as it can go; called once the window has taken in what the service
/// said. When the project is gone the projects page is shown.
pub fn advance(app: &mut App) {
    loop {
        let Some(job) = &mut app.projects.settings.job else {
            return;
        };
        let here = app.project.as_ref() == Some(&job.project);
        if let Some((key, last)) = job.out.take() {
            match projects::outcome(app, &key) {
                projects::Outcome::Busy => {
                    if let Some(job) = &mut app.projects.settings.job {
                        job.out = Some((key, last));
                    }
                    return;
                }
                projects::Outcome::Failed(why) => {
                    // Where the person is by now.
                    if here && app.screen == Screen::ProjectSettings {
                        app.projects.settings.error = why;
                    } else {
                        app.state.error = Some(why);
                    }
                    app.projects.settings.job = None;
                    return;
                }
                projects::Outcome::Done(_) if last => {
                    app.projects.settings.job = None;
                    if here {
                        let shown = app.screen.of_project();
                        app.project = None;
                        if shown {
                            app.go(Screen::Projects);
                        }
                    }
                    return;
                }
                projects::Outcome::Done(_) => {}
            }
        }
        let Some(job) = &mut app.projects.settings.job else {
            return;
        };
        let Some((command, fields)) = job.queue.pop_front() else {
            app.projects.settings.job = None;
            return;
        };
        job.serial += 1;
        let key = format!("{DELETE}:{}", job.serial);
        job.out = Some((key.clone(), job.queue.is_empty()));
        app.run(&key, command, fields, &[]);
    }
}
