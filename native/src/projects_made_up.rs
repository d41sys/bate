//! What the made-up service answers to the project pages (`list_room`, `send_room`, `set_project`,
//! `create_bot`, `add_roles`, `list_surfaces`, `read_surface`, `act_surface`, ...): a small world
//! that changes as the window changes it, so that a test or a picture sees what the real service
//! would say after each change. Nothing here is the service.

use crate::fixture::{Data, Fixture, Reply};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What the made-up service keeps beside the projects: the room of each, and a count for the ids
/// it gives.
struct Held {
    room: HashMap<String, Vec<Value>>,
    next_project: u32,
    next_bot: u32,
}

fn line(seq: u32, from: &str, to: &str, text: &str, minutes_ago: i64) -> Value {
    let at = crate::app::picture_now() - minutes_ago * 60_000;
    json!({"seq": seq, "from": from, "to": to, "text": text, "atMs": at})
}

fn room() -> Vec<Value> {
    vec![
        line(
            1,
            "",
            "b1",
            "Which trees need pruning before the frost?",
            42,
        ),
        line(
            2,
            "b1",
            "",
            "Three do:\n\n- **Row 2**, the plums\n- Row 5, the old pear\n- The quince by the gate\n\nI will write the list into `notes/pruning.md`.",
            41,
        ),
        line(3, "", "b2", "Can you check the frost dates for us?", 12),
        line(
            4,
            "b2",
            "",
            "The last frost here is usually in **April**, so prune in the next two weeks.",
            11,
        ),
    ]
}

/// The surfaces of the orchard: a table, a tree and some code.
fn surfaces() -> Value {
    json!({"surfaces": [
        {"uri": "surface://orchard/trees", "name": "Trees", "description": "What grows where", "kind": "table"},
        {"uri": "surface://orchard/plots", "name": "Plots", "kind": "tree"},
        {"uri": "surface://orchard/prune.py", "name": "Pruning script", "description": "Sorts the trees by age", "kind": "code"},
    ]})
}

/// One part of a surface, `limit` items from `offset`.
fn part(uri: &str, offset: usize, limit: usize) -> Value {
    match uri {
        "surface://orchard/trees" => {
            let total = 250;
            let rows: Vec<Value> = (offset..total.min(offset + limit))
                .map(|n| {
                    let note = if n % 7 == 0 {
                        "Grafted from the old tree by the gate, so it needs more care in a dry spring"
                    } else {
                        "Fine"
                    };
                    json!({"id": format!("t{}", n + 1), "cells": [
                        format!("Tree {}", n + 1),
                        format!("Row {}", n / 10 + 1),
                        format!("{}", 1990 + n % 30),
                        note,
                    ]})
                })
                .collect();
            json!({"kind": "table", "offset": offset, "total": total, "select": "pick", "open": "open",
                "actions": [{"tool": "water", "label": "Water"},
                    {"tool": "note", "label": "Add a note", "input": true}],
                "columns": ["Tree", "Row", "Planted", "Notes"], "rows": rows})
        }
        "surface://orchard/plots" => {
            let nodes = [
                ("orchard", "Orchard", 0),
                ("north", "North side", 1),
                ("plums", "Plums", 2),
                ("pears", "Pears", 2),
                ("south", "South side", 1),
                ("apples", "Apples", 2),
                ("quince", "Quince", 2),
                ("gate", "By the gate", 1),
            ];
            let nodes: Vec<Value> = nodes
                .iter()
                .skip(offset)
                .take(limit)
                .map(|(id, label, depth)| json!({"id": id, "label": label, "depth": depth}))
                .collect();
            json!({"kind": "tree", "offset": offset, "total": 8, "select": "pick", "actions": [],
                "nodes": nodes})
        }
        "surface://orchard/prune.py" => {
            let lines = [
                "import json",
                "",
                "def oldest_first(trees):",
                "    return sorted(trees, key=lambda t: t[\"planted\"])",
                "",
                "with open(\"trees.json\") as f:",
                "    print(oldest_first(json.load(f)))",
            ];
            let shown: Vec<&str> = lines.iter().copied().skip(offset).take(limit).collect();
            json!({"kind": "code", "offset": offset, "total": lines.len(), "language": "python",
                "actions": [], "lines": shown})
        }
        _ => {
            json!({"kind": "code", "offset": 0, "total": 0, "language": "", "actions": [], "lines": []})
        }
    }
}

fn role_name(path: &str) -> String {
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .split('.')
        .next()
        .unwrap_or_default();
    let mut chars = stem.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

/// The roles a `read_roles` or an `add_roles` is about: `(name, path, shipped)`.
fn roles_of(request: &Value) -> Vec<(String, String, Option<String>)> {
    let paths = request["paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            p.as_str()
                .map(|p| (role_name(p), p.to_owned(), None::<String>))
        });
    let shipped = request["shipped"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str())
        .map(|s| (role_name(s), String::new(), Some(s.to_owned())));
    paths.chain(shipped).collect()
}

/// The bots of a project say so themselves: each bot's `project` follows the projects' lists.
fn sync_bots(data: &mut Data) {
    let projects = data.projects.clone();
    for bot in &mut data.bots {
        let id = bot["id"].clone();
        let of = projects
            .iter()
            .find(|p| p["bots"].as_array().is_some_and(|b| b.contains(&id)));
        match of {
            Some(p) => bot["project"] = json!({"id": p["id"], "name": p["name"]}),
            None => {
                if let Some(fields) = bot.as_object_mut() {
                    fields.remove("project");
                }
            }
        }
    }
}

fn changed() -> Vec<Value> {
    vec![
        json!({"type": "projects_changed"}),
        json!({"type": "bots_changed"}),
    ]
}

/// Where the made-up bots' folders are: in the service's own folder, which is removed with it.
pub fn home(service: &Fixture) -> PathBuf {
    service
        .socket()
        .parent()
        .map_or_else(|| PathBuf::from("."), |p| p.join("home"))
}

/// Maple's folder has a note to open from a link and a file that cannot be shown as text.
/// A picture of 8 by 4 pixels, all one colour: the bot's `chart.png`.
const CHART: [u8; 75] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 4, 8, 6, 0,
    0, 0, 179, 205, 126, 240, 0, 0, 0, 18, 73, 68, 65, 84, 120, 156, 99, 56, 97, 163, 241, 31, 31,
    102, 160, 189, 2, 0, 219, 51, 69, 97, 90, 224, 183, 232, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
    96, 130,
];

/// Maple's chart, as it wrote it and as `page_view` drew it.
pub const PEARS: &[u8] = include_bytes!("made_up_pages/pears.svg");
pub const PEARS_DRAWN: &[u8] = include_bytes!("made_up_pages/pears.png");
/// Maple's page.
pub const PAGE: &[u8] = include_bytes!("made_up_pages/pears.html");

/// Stands in for the system's web view in a picture: no window opens, and a page
/// is at once seen as its source.
pub struct Viewer;

impl crate::pane::Viewer for Viewer {
    fn show(&self, page: crate::pane::Seen) {
        (page.source)();
    }

    fn draw(&self, _: Vec<u8>, done: Box<dyn FnOnce(crate::pane::Drawn)>) {
        done(Ok(PEARS_DRAWN.to_vec()));
    }
}

fn write_files(home: &Path) {
    let own = home.join("bots").join("b1");
    let made = std::fs::create_dir_all(own.join("notes"))
        .and_then(|()| {
            std::fs::write(
                own.join("notes").join("pears.md"),
                "# Pears\n\nPick in late September.\nThe old tree by the gate needs more care.\n",
            )
        })
        .and_then(|()| std::fs::write(own.join("chart.png"), CHART))
        .and_then(|()| std::fs::write(own.join("pears.svg"), PEARS))
        .and_then(|()| std::fs::write(own.join("pears.html"), PAGE))
        .and_then(|()| std::fs::write(own.join("report.pdf"), [0u8, 1, 2]));
    made.expect("the made-up folder of a bot is written");
}

/// Has the service answer what the project pages ask of it, and change what they change.
pub fn install(service: &Fixture) {
    write_files(&home(service));
    service.change(|data| {
        // Maple's last words link to a file of its folder.
        if let Some(rows) = data.transcripts.get_mut("b1")
            && let Some(last) = rows.last().cloned()
        {
            rows.push(
                json!({"seq": last["seq"].as_i64().unwrap_or(0) + 1, "at": last["at"],
                "entry": {"type": "text",
                    "delta": "\n\nThe pears are in [the pear note](notes/pears.md), \
                        as [a chart](pears.svg) and on [a page](pears.html)."}}),
            );
        }
    });
    let held = Arc::new(Mutex::new(Held {
        room: HashMap::from([("p1".to_owned(), room())]),
        next_project: 3,
        next_bot: 7,
    }));

    let h = Arc::clone(&held);
    service.answer_with("list_room", move |_, request| {
        let id = request["projectId"].as_str().unwrap_or_default();
        let held = h.lock().expect("lock");
        json!({"room": held.room.get(id).cloned().unwrap_or_default()})
    });
    let h = Arc::clone(&held);
    service.answer_with("send_room", move |data, request| {
        let id = request["projectId"].as_str().unwrap_or_default().to_owned();
        let project = data
            .projects
            .iter()
            .find(|p| p["id"] == id.as_str())
            .cloned();
        let members: Vec<Value> = project
            .as_ref()
            .and_then(|p| p["bots"].as_array().cloned())
            .unwrap_or_default();
        let to = match request["to"].as_str() {
            Some(to) => to.to_owned(),
            None => project
                .as_ref()
                .and_then(|p| p["lead"].as_str().map(str::to_owned))
                .or_else(|| members.first().and_then(|b| b.as_str().map(str::to_owned)))
                .unwrap_or_default(),
        };
        let queued = data
            .bots
            .iter()
            .any(|b| b["id"] == to.as_str() && b["busy"] == true);
        let mut held = h.lock().expect("lock");
        let lines = held.room.entry(id.clone()).or_default();
        let seq = lines.len() as u32 + 1;
        lines.push(line(
            seq,
            "",
            &to,
            request["text"].as_str().unwrap_or_default(),
            0,
        ));
        Reply {
            data: json!({"seq": seq, "to": to, "queued": queued}),
            then: vec![json!({"type": "room_changed", "projectId": id})],
        }
    });

    let h = Arc::clone(&held);
    service.answer_with("set_project", move |data, request| {
        let mut project = request["project"].clone();
        let mut held = h.lock().expect("lock");
        if project["id"].is_null() {
            project["id"] = json!(format!("p{}", held.next_project));
            held.next_project += 1;
            if project["folder"] == "" {
                project["folder"] = json!(format!(
                    "projects/{}",
                    project["id"].as_str().unwrap_or_default()
                ));
            }
            data.projects.push(project.clone());
        } else if let Some(p) = data.projects.iter_mut().find(|p| p["id"] == project["id"]) {
            *p = project.clone();
        }
        sync_bots(data);
        Reply {
            data: json!({"project": project}),
            then: changed(),
        }
    });
    let h = Arc::clone(&held);
    service.answer_with("create_bot", move |data, request| {
        let mut held = h.lock().expect("lock");
        let bot = json!({"id": format!("b{}", held.next_bot), "name": request["name"],
            "color": "#6f8f3d", "createdAt": 0, "model": "model-one"});
        held.next_bot += 1;
        data.bots.push(bot.clone());
        Reply {
            data: json!({"bot": bot}),
            then: vec![json!({"type": "bots_changed"})],
        }
    });
    service.answer_with("delete_bot", |data, request| {
        data.bots.retain(|b| b["id"] != request["bot"]);
        for project in &mut data.projects {
            if let Some(bots) = project["bots"].as_array_mut() {
                bots.retain(|b| *b != request["bot"]);
            }
        }
        Reply {
            data: json!({}),
            then: changed(),
        }
    });
    service.answer_with("delete_project", |data, request| {
        data.projects.retain(|p| p["id"] != request["projectId"]);
        sync_bots(data);
        Reply {
            data: json!({}),
            then: changed(),
        }
    });
    service.answer_with("read_roles", |_, request| {
        let roles: Vec<Value> = roles_of(request)
            .into_iter()
            .map(|(name, path, shipped)| {
                let mut role = json!({"path": path, "name": name, "instructions": "Does the work it is given.",
                    "skills": [], "levels": {}, "raises": if shipped.is_some() { json!(["run"]) } else { json!([]) }});
                if let Some(shipped) = shipped {
                    role["shipped"] = json!(shipped);
                    role.as_object_mut().map(|o| o.remove("path"));
                }
                role
            })
            .collect();
        json!({"roles": roles})
    });
    let h = Arc::clone(&held);
    service.answer_with("add_roles", move |data, request| {
        let mut held = h.lock().expect("lock");
        let mut ids = Vec::new();
        for (name, _, shipped) in roles_of(request) {
            let id = format!("b{}", held.next_bot);
            held.next_bot += 1;
            data.bots.push(
                json!({"id": id, "name": name, "color": "#6f8f3d", "createdAt": 0,
                "model": "model-one"}),
            );
            if let Some(project) = data
                .projects
                .iter_mut()
                .find(|p| p["id"] == request["projectId"])
            {
                if let Some(bots) = project["bots"].as_array_mut() {
                    bots.push(json!(id));
                }
                if shipped.as_deref() == Some("lead") && project["lead"].is_null() {
                    project["lead"] = json!(id);
                }
            }
            ids.push(id);
        }
        sync_bots(data);
        Reply {
            data: json!({"bots": ids}),
            then: changed(),
        }
    });

    service.answer_with("list_surfaces", |_, request| {
        if request["projectId"] == "p1" {
            surfaces()
        } else {
            json!({"surfaces": []})
        }
    });
    service.answer_with("read_surface", |_, request| {
        part(
            request["uri"].as_str().unwrap_or_default(),
            request["offset"].as_u64().unwrap_or_default() as usize,
            request["limit"].as_u64().unwrap_or(100) as usize,
        )
    });
    service.answer_with("act_surface", |_, request| {
        let target = request["target"].as_str().unwrap_or_default();
        match request["tool"].as_str().unwrap_or_default() {
            "water" => json!({"ok": true, "text": format!("Watered {target}.")}),
            "open" => json!({"ok": true, "text": format!("Opened {target}.")}),
            "pick" => json!({"ok": true, "text": ""}),
            "note" => json!({"ok": true, "text": ""}),
            _ => json!({"ok": false, "text": ""}),
        }
    });
    service.answer("watch_surfaces", json!({}));
}
