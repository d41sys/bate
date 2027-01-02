//! What the made-up service answers to a bot's Routines, Memory, Files, Channels and Mail: a small world
//! that changes as the window changes it (and says so with the frames the real service sends), so
//! that a test or a picture sees what the service would say after each change. Nothing here is the
//! service.
//!
//! Maple (`b1`) has three routines (one on a schedule, one after another bot, one that watches a
//! connector), notes of its own and of its project, a Telegram channel with a chat paired and
//! three messages with Quill (`b2`).

use crate::app::picture_now;
use crate::fixture::{Fixture, Reply};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// One note: its name, its text and when it last changed.
#[derive(Clone)]
struct Note {
    name: String,
    text: String,
    modified_ms: i64,
}

/// What the made-up service keeps beside the bots.
#[derive(Default)]
struct Held {
    /// Each bot's routines, as `list_routines` says them.
    routines: HashMap<String, Vec<Value>>,
    /// The past runs of every routine, newest first.
    runs: Vec<Value>,
    /// The notes of each `bot:<id>` and `project:<id>`.
    notes: HashMap<String, Vec<Note>>,
    /// The notes that are gone: `{name, bytes, atMs, by, id}`.
    deleted: HashMap<String, Vec<Value>>,
    /// The earlier versions of each note, newest first, by `<whose>/<name>`.
    versions: HashMap<String, Vec<Value>>,
    /// Each bot's channels.
    channels: HashMap<String, Vec<Value>>,
    mail: Vec<Value>,
    serial: u32,
}

fn ago(minutes: i64) -> i64 {
    picture_now() - minutes * 60_000
}

/// The target of a request about notes: `bot:<id>` or `project:<id>`.
fn whose(request: &Value) -> String {
    match request["projectId"].as_str() {
        Some(id) => format!("project:{id}"),
        None => format!("bot:{}", request["bot"].as_str().unwrap_or_default()),
    }
}

fn changed(whose: &str) -> Value {
    match whose.split_once(':') {
        Some(("project", id)) => json!({"type": "memory_changed", "projectId": id}),
        Some((_, id)) => json!({"type": "memory_changed", "bot": id}),
        None => json!({"type": "memory_changed"}),
    }
}

fn text<'a>(request: &'a Value, field: &str) -> &'a str {
    request[field].as_str().unwrap_or_default()
}

fn world() -> Held {
    let mut h = Held::default();
    h.routines.insert(
        "b1".into(),
        vec![
            json!({"id": "r1", "name": "Morning digest",
                "prompt": "Summarise what the project's bots did since yesterday.",
                "enabled": true, "webhook": false, "chat": true,
                "schedule": {"frequency": "daily", "interval": 1, "time": "08:00"},
                "nextRunMs": picture_now() + 14 * 3_600_000,
                "lastRun": {"atMs": ago(600), "outcome": "done", "by": "schedule",
                    "tokens": {"input": 18200, "cached": 12000, "output": 640},
                    "costMicros": 38_000},
                "tokenLimit": 200_000,
                "cost": {"perRun": 18840, "perRunMicros": 38_000, "month": 570_000,
                    "monthMicros": 1_200_000, "limit": 200_000, "limitMicros": 410_000,
                    "today": 18840}}),
            json!({"id": "r2", "name": "Check Quill's work",
                "prompt": "Read Quill's last answer and say what is missing.",
                "enabled": true, "webhook": false, "chat": false,
                "after": {"bot": "b2", "outcome": "done"},
                "lastRun": {"atMs": ago(180), "outcome": "done", "by": "after"}}),
            json!({"id": "r3", "name": "New issues",
                "prompt": "A tracker issue was opened or changed: say what it needs.",
                "enabled": false, "webhook": false, "chat": false,
                "watch": {"connector": "tracker", "tool": "list_issues",
                    "arguments": {"state": "open"}, "every": 15},
                "lastCheck": {"atMs": ago(20), "changed": false}}),
        ],
    );
    h.routines.insert("b2".into(), Vec::new());
    h.runs = vec![
        json!({"atMs": ago(600), "outcome": "done", "by": "schedule",
            "tokens": {"input": 18200, "cached": 12000, "output": 640},
            "costMicros": 38_000,
            "structuredOutput": {"open": 3, "items": [{"title": "Fix the updater"}, {"title": "Check the manifest"}]},
            "diff": {"changes": [
                {"path": "open", "before": "2", "after": "3"},
                {"path": "items[1]", "after": "{\"title\":\"Check the manifest\"}"}]}}),
        json!({"atMs": ago(2040), "outcome": "done", "by": "user",
            "tokens": {"input": 16900, "cached": 11000, "output": 580}, "unpriced": true,
            "structuredOutput": {"open": 2, "items": [{"title": "Fix the updater"}]}}),
        json!({"atMs": ago(3480), "outcome": "skipped", "reason": "busy"}),
    ];
    let note = |name: &str, text: &str, minutes: i64| Note {
        name: name.into(),
        text: text.into(),
        modified_ms: ago(minutes),
    };
    h.notes.insert(
        "bot:b1".into(),
        vec![
            note(
                "firmware-layout.md",
                "# Layout\n\n- `0x0000` header\n- `0x0040` SquashFS root\n- `0x7f000` configuration, plain text\n",
                300,
            ),
            note(
                "update-check.md",
                "# Update check\n\nAsks `updates.example.net` every 6 hours.\n",
                30,
            ),
        ],
    );
    h.notes.insert(
        "project:p1".into(),
        vec![
            note(
                "findings.md",
                "# Findings\n\n1. The updater checks a manifest, not a signature.\n2. The serial number goes out in the request.\n",
                120,
            ),
            note(
                "glossary.md",
                "# Words\n\n**Manifest**: the JSON file an update server answers with.\n",
                60 * 24 * 3,
            ),
        ],
    );
    h.deleted.insert(
        "bot:b1".into(),
        vec![json!({"name": "draft-plan.md", "bytes": 96, "atMs": ago(420), "by": "user", "id": "v3"})],
    );
    let versions = json!([
        {"id": "v2", "atMs": ago(120), "bytes": 410, "by": "bot"},
        {"id": "v1", "atMs": ago(1800), "bytes": 380, "by": "user"},
    ]);
    h.versions.insert(
        "bot:b1/firmware-layout.md".into(),
        versions.as_array().cloned().unwrap_or_default(),
    );
    h.versions.insert(
        "bot:b1/draft-plan.md".into(),
        vec![json!({"id": "v3", "atMs": ago(420), "bytes": 96, "by": "user"})],
    );
    h.channels.insert(
        "b1".into(),
        vec![
            json!({"kind": "telegram", "hasToken": true, "pairing": false, "connected": true,
                "account": "@maple_bot", "chats": [{"chat": "1001", "name": "Sam's phone"}],
                "error": null}),
            json!({"kind": "discord", "hasToken": false, "pairing": false, "chats": [], "error": null}),
            json!({"kind": "slack", "hasToken": true, "pairing": false, "chats": [],
                "error": "app-level token: refused (200 OK): invalid_auth"}),
        ],
    );
    h.mail = vec![
        json!({"seq": 1, "from": "b1", "to": "b2", "state": "answered", "atMs": ago(180),
            "text": "Read `updater` and list the functions that touch the manifest.",
            "answer": "Fourteen, in four groups; the list is in notes/functions.md.",
            "check": {"command": "test -s notes/functions.md", "state": "passed", "note": "", "output": ""}}),
        json!({"seq": 2, "from": "b2", "to": "b1", "state": "working", "atMs": ago(20),
            "text": "Which key signs the manifest, if any?",
            "check": {"command": "grep -q 'ed25519' notes/keys.md", "state": null, "note": "", "output": ""}}),
        json!({"seq": 3, "from": "b1", "to": "b2", "state": "waiting", "atMs": ago(2),
            "text": "Trace the updater's network calls."}),
    ];
    h
}

/// Has the service answer, and change, what a bot's Routines, Memory, Files, Channels and Mail ask of it.
pub fn install(service: &Fixture) {
    service.change(|data| {
        // Bram is run by an installed agent, which keeps its own memory.
        for bot in &mut data.bots {
            if bot["id"] == "b3" {
                bot["agent"] = json!(["scout-agent", "--acp"]);
            }
        }
    });
    let held = Arc::new(Mutex::new(world()));
    routines(service, &held);
    memory(service, &held);
    channels(service, &held);
    mail(service, &held);
    files(service);
}

/// What Maple made: a file for each way a row can be.
fn files(service: &Fixture) {
    service.answer_with("bot_files", |_, request| {
        let file = |path: &str, kind: &str, minutes: i64, more: Value| {
            let mut file = json!({"path": format!("/Users/sam/orchard/{path}"),
                "name": path.rsplit('/').next(), "kind": kind, "opens": false,
                "atMs": ago(minutes), "turnId": format!("turn-{minutes}")});
            for (k, v) in more.as_object().into_iter().flatten() {
                file[k] = v.clone();
            }
            file
        };
        let all = [
            file("reports/harvest.pdf", "PDF", 40,
                json!({"bytes": 482_300, "opens": true, "conversation": "c-b1"})),
            file("notes/plum-jam.md", "Text", 1_560,
                json!({"bytes": 3_120, "opens": true, "conversation": "c-b1-plums"})),
            file("tools/count-trees.sh", "Script", 4_400, json!({"bytes": 640,
                "note": "It is marked as a program, so it is only shown in Finder.",
                "conversation": "c-b1-pears"})),
            file("old/frost.csv", "Spreadsheet", 5_900, json!({
                "refused": "It was moved or removed.", "conversation": "c-b1-pears"})),
            file("The yields of every tree on the south wall, by variety and by year, 2019 to 2026.xlsx",
                "Spreadsheet", 130_000, json!({"bytes": 48_200, "opens": true})),
        ];
        let text = text(request, "text").to_lowercase();
        let maple = request["bot"] == "b1";
        let found: Vec<&Value> = (all.iter())
            .filter(|f| maple && f["name"].as_str().is_some_and(|n| n.to_lowercase().contains(&text)))
            .collect();
        json!({"files": found, "more": false})
    });
    service.answer_with(
        "turn_file",
        |_, request| json!({"path": request["path"], "opens": true}),
    );
}

fn routines(service: &Fixture, held: &Arc<Mutex<Held>>) {
    let frame = |bot: &str| json!({"type": "routines_changed", "bot": bot});
    let h = Arc::clone(held);
    service.answer_with("list_routines", move |_, request| {
        let h = h.lock().expect("lock");
        json!({"routines": h.routines.get(text(request, "bot")).cloned().unwrap_or_default()})
    });
    service.answer_with("preview_schedule", move |_, request| {
        let input = text(request, "text");
        let default_tz = text(request, "timezone");
        let fallback_tz = if default_tz.is_empty() {
            "UTC"
        } else {
            default_tz
        };
        let parsed = proto::routines::parse_natural_schedule(input, fallback_tz)
            .expect("valid schedule in preview");
        let base = picture_now();
        json!({
            "schedule": parsed.schedule,
            "canonical": parsed.canonical,
            "timezone": parsed.timezone,
            "nextRuns": [base + 3_600_000, base + 90_000_000, base + 176_400_000],
            "nextRunsFormatted": [
                "Mon, 2026-11-23 09:30 (-05:00)",
                "Tue, 2026-11-24 09:30 (-05:00)",
                "Wed, 2026-11-25 09:30 (-05:00)",
            ],
        })
    });
    let h = Arc::clone(held);
    service.answer_with("set_routine", move |_, request| {
        let mut h = h.lock().expect("lock");
        let bot = text(request, "bot").to_owned();
        let mut routine = request["routine"].clone();
        let id = routine["id"].as_str().map(str::to_owned);
        h.serial += 1;
        let list = h.routines.entry(bot.clone()).or_default();
        let at = id
            .as_deref()
            .and_then(|id| list.iter().position(|r| r["id"] == id));
        let id = id.unwrap_or_else(|| format!("r-made-{}", list.len() + 1));
        routine["id"] = json!(id);
        // What the service works out is not the window's to say.
        for kept in ["nextRunMs", "lastRun", "backoff", "lastCheck"] {
            if let Some(at) = at
                && !list[at][kept].is_null()
            {
                routine[kept] = list[at][kept].clone();
            }
        }
        if routine["webhook"] == true {
            routine["hookUrl"] = json!(format!("http://127.0.0.1:47474/hook/{id}"));
        } else if let Some(fields) = routine.as_object_mut() {
            fields.remove("hookUrl");
        }
        match at {
            Some(at) => list[at] = routine.clone(),
            None => list.push(routine.clone()),
        }
        Reply {
            data: json!({"routine": routine}),
            then: vec![frame(&bot)],
        }
    });
    let h = Arc::clone(held);
    service.answer_with("run_routine", move |_, request| {
        let mut h = h.lock().expect("lock");
        let bot = text(request, "bot").to_owned();
        let run = json!({"atMs": picture_now(), "outcome": "done", "by": "user"});
        if let Some(r) = h
            .routines
            .entry(bot.clone())
            .or_default()
            .iter_mut()
            .find(|r| r["id"] == request["routineId"])
        {
            r["lastRun"] = run.clone();
        }
        h.runs.insert(0, run);
        Reply {
            data: json!({"skipped": null}),
            then: vec![frame(&bot)],
        }
    });
    let h = Arc::clone(held);
    service.answer_with("delete_routine", move |_, request| {
        let mut h = h.lock().expect("lock");
        let bot = text(request, "bot").to_owned();
        h.routines
            .entry(bot.clone())
            .or_default()
            .retain(|r| r["id"] != request["routineId"]);
        Reply {
            data: json!({}),
            then: vec![frame(&bot)],
        }
    });
    let h = Arc::clone(held);
    service.answer_with(
        "list_routine_runs",
        move |_, _| json!({"runs": h.lock().expect("lock").runs.clone()}),
    );
}

fn memory(service: &Fixture, held: &Arc<Mutex<Held>>) {
    let h = Arc::clone(held);
    service.answer_with("list_memory", move |_, request| {
        let h = h.lock().expect("lock");
        let notes: Vec<Value> = h
            .notes
            .get(&whose(request))
            .into_iter()
            .flatten()
            .map(|n| {
                json!({
                    "name": n.name,
                    "bytes": n.text.len(),
                    "modifiedMs": n.modified_ms,
                    "first": crate::memory::first_line(&n.text),
                })
            })
            .collect();
        json!({"notes": notes})
    });
    let h = Arc::clone(held);
    service.answer_with("read_memory", move |_, request| {
        let h = h.lock().expect("lock");
        let found = h
            .notes
            .get(&whose(request))
            .into_iter()
            .flatten()
            .find(|n| n.name == text(request, "name"));
        json!({"text": found.map_or("", |n| n.text.as_str())})
    });
    let h = Arc::clone(held);
    service.answer_with("write_memory", move |_, request| {
        let mut h = h.lock().expect("lock");
        let (whose, name, body) = (whose(request), text(request, "name"), text(request, "text"));
        let list = h.notes.entry(whose.clone()).or_default();
        let at = list.iter().position(|n| n.name == name);
        let replaced = at.map(|at| list[at].clone());
        let note = Note {
            name: name.to_owned(),
            text: body.to_owned(),
            modified_ms: picture_now(),
        };
        match at {
            Some(at) => list[at] = note,
            None => list.push(note),
        }
        list.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some(old) = replaced {
            h.serial += 1;
            let version = json!({"id": format!("v-made-{}", h.serial), "atMs": picture_now(),
                "bytes": old.text.len(), "by": "user"});
            h.versions
                .entry(format!("{whose}/{name}"))
                .or_default()
                .insert(0, version);
        }
        Reply {
            data: json!({}),
            then: vec![changed(&whose)],
        }
    });
    let h = Arc::clone(held);
    service.answer_with("delete_memory", move |_, request| {
        let mut h = h.lock().expect("lock");
        let (whose, name) = (whose(request), text(request, "name").to_owned());
        let list = h.notes.entry(whose.clone()).or_default();
        let Some(at) = list.iter().position(|n| n.name == name) else {
            return Reply::from(json!({}));
        };
        let gone = list.remove(at);
        h.serial += 1;
        let id = format!("v-made-{}", h.serial);
        let version = json!({"id": id, "atMs": picture_now(), "bytes": gone.text.len(), "by": "user"});
        h.versions
            .entry(format!("{whose}/{name}"))
            .or_default()
            .insert(0, version);
        h.deleted.entry(whose.clone()).or_default().push(
            json!({"name": name, "bytes": gone.text.len(), "atMs": picture_now(), "by": "user", "id": id}),
        );
        Reply {
            data: json!({}),
            then: vec![changed(&whose)],
        }
    });
    let h = Arc::clone(held);
    service.answer_with("list_deleted_memory", move |_, request| {
        let h = h.lock().expect("lock");
        json!({"notes": h.deleted.get(&whose(request)).cloned().unwrap_or_default()})
    });
    let h = Arc::clone(held);
    service.answer_with("list_memory_versions", move |_, request| {
        let h = h.lock().expect("lock");
        let key = format!("{}/{}", whose(request), text(request, "name"));
        json!({"versions": h.versions.get(&key).cloned().unwrap_or_default()})
    });
    let h = Arc::clone(held);
    service.answer_with("restore_memory_version", move |_, request| {
        let mut h = h.lock().expect("lock");
        let (whose, name) = (whose(request), text(request, "name").to_owned());
        h.deleted
            .entry(whose.clone())
            .or_default()
            .retain(|d| d["name"] != name.as_str());
        let list = h.notes.entry(whose.clone()).or_default();
        let restored = format!("# {name}\n\nAs it was.\n");
        match list.iter_mut().find(|n| n.name == name) {
            Some(n) => {
                n.text = restored;
                n.modified_ms = picture_now();
            }
            None => list.push(Note {
                name,
                text: restored,
                modified_ms: picture_now(),
            }),
        }
        list.sort_by(|a, b| a.name.cmp(&b.name));
        Reply {
            data: json!({}),
            then: vec![changed(&whose)],
        }
    });
    let h = Arc::clone(held);
    service.answer_with("forget_memory", move |_, request| {
        let mut h = h.lock().expect("lock");
        let bot = text(request, "bot").to_owned();
        let query = text(request, "text").trim().to_ascii_lowercase();
        let dry_run = request["dryRun"].as_bool().unwrap_or(false);
        let whose = format!("bot:{bot}");
        let matched: Vec<Note> = h
            .notes
            .get(&whose)
            .into_iter()
            .flatten()
            .filter(|n| {
                !query.is_empty()
                    && (n.name.to_ascii_lowercase().contains(&query)
                        || n.text.to_ascii_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        let removed_notes: Vec<String> = matched.iter().map(|n| n.name.clone()).collect();
        let redacted_transcripts = if query.is_empty() {
            0
        } else {
            h.mail
                .iter()
                .filter(|m| {
                    (m["from"] == bot || m["to"] == bot)
                        && m.to_string().to_ascii_lowercase().contains(&query)
                })
                .count() as u64
        };
        let mut then = Vec::new();
        if !dry_run && !matched.is_empty() {
            if let Some(list) = h.notes.get_mut(&whose) {
                list.retain(|n| !removed_notes.contains(&n.name));
            }
            for gone in &matched {
                h.serial += 1;
                let id = format!("v-made-{}", h.serial);
                let version = json!({
                    "id": id,
                    "atMs": picture_now(),
                    "bytes": gone.text.len(),
                    "by": "user",
                });
                h.versions
                    .entry(format!("{whose}/{}", gone.name))
                    .or_default()
                    .insert(0, version);
                h.deleted.entry(whose.clone()).or_default().push(json!({
                    "name": gone.name,
                    "bytes": gone.text.len(),
                    "atMs": picture_now(),
                    "by": "user",
                    "id": id,
                }));
            }
            then.push(changed(&whose));
        }
        Reply {
            data: json!({
                "removedNotes": removed_notes,
                "redactedTranscripts": redacted_transcripts,
                "dryRun": dry_run,
            }),
            then,
        }
    });
}

fn channels(service: &Fixture, held: &Arc<Mutex<Held>>) {
    let frame = |bot: &str| json!({"type": "channels_changed", "bot": bot});
    let h = Arc::clone(held);
    service.answer_with("get_channels", move |_, request| {
        let h = h.lock().expect("lock");
        let own = h.channels.get(text(request, "bot")).cloned();
        json!({"channels": own.unwrap_or_else(|| vec![
            json!({"kind": "telegram", "hasToken": false, "pairing": false, "chats": [], "error": null}),
            json!({"kind": "discord", "hasToken": false, "pairing": false, "chats": [], "error": null}),
            json!({"kind": "slack", "hasToken": false, "pairing": false, "chats": [], "error": null}),
        ])})
    });
    let h = Arc::clone(held);
    service.answer_with("set_channel", move |_, request| {
        let mut h = h.lock().expect("lock");
        let bot = text(request, "bot").to_owned();
        let kind = text(request, "kind");
        // A switch alone changes no token.
        let groups = request["allowGroups"].as_bool();
        let token = request["token"] != "";
        if let Some(c) = h
            .channels
            .entry(bot.clone())
            .or_default()
            .iter_mut()
            .find(|c| c["kind"] == kind)
        {
            if let Some(on) = groups {
                c["allowGroups"] = json!(on);
            } else {
                c["hasToken"] = json!(token);
            }
            if !token {
                c["pairing"] = json!(false);
                c["chats"] = json!([]);
            }
        }
        Reply {
            data: json!({}),
            then: vec![frame(&bot)],
        }
    });
    let h = Arc::clone(held);
    service.answer_with("pair_channel", move |_, request| {
        let mut h = h.lock().expect("lock");
        let bot = text(request, "bot").to_owned();
        let kind = text(request, "kind");
        if let Some(c) = h
            .channels
            .entry(bot.clone())
            .or_default()
            .iter_mut()
            .find(|c| c["kind"] == kind)
        {
            c["pairing"] = json!(true);
        }
        Reply {
            data: json!({"code": "482913", "expiresAt": picture_now() + 5 * 60_000}),
            then: vec![frame(&bot)],
        }
    });
    let h = Arc::clone(held);
    service.answer_with("remove_chat", move |_, request| {
        let mut h = h.lock().expect("lock");
        let bot = text(request, "bot").to_owned();
        let kind = text(request, "kind");
        if let Some(c) = h
            .channels
            .entry(bot.clone())
            .or_default()
            .iter_mut()
            .find(|c| c["kind"] == kind)
            && let Some(chats) = c["chats"].as_array_mut()
        {
            chats.retain(|chat| chat["chat"] != request["chat"]);
        }
        Reply {
            data: json!({}),
            then: vec![frame(&bot)],
        }
    });
}

fn mail(service: &Fixture, held: &Arc<Mutex<Held>>) {
    let h = Arc::clone(held);
    service.answer_with("list_mail", move |_, request| {
        let h = h.lock().expect("lock");
        let bot = text(request, "bot");
        let mail: Vec<Value> = h
            .mail
            .iter()
            .filter(|m| m["from"] == bot || m["to"] == bot)
            .cloned()
            .collect();
        json!({"mail": mail})
    });
    let h = Arc::clone(held);
    service.answer_with("cancel_mail", move |_, request| {
        let mut h = h.lock().expect("lock");
        if let Some(m) = h
            .mail
            .iter_mut()
            .find(|m| m["seq"] == request["seq"] && m["state"] == "waiting")
        {
            m["state"] = json!("answered");
            m["error"] = json!("the user cancelled it");
            m["cancelled"] = json!(true);
        }
        Reply {
            data: json!({}),
            then: vec![json!({"type": "mail_changed"})],
        }
    });
}
