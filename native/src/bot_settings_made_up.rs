//! What the made-up service answers to a bot's Settings (`get_permissions`, `get_usage`,
//! `set_bot`, ...): a small world that changes as the window changes it, so that a test or a
//! picture sees what the real service would say after each change. Nothing here is the service.

use crate::fixture::{Fixture, Reply};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// What the made-up service keeps beside the bots: by bot, what is not a field of the bot itself.
struct Held {
    permissions: HashMap<String, Value>,
    secrets: HashMap<String, Vec<Value>>,
    limits: HashMap<String, Value>,
    spend_caps: HashMap<String, Value>,
    /// The installed agents, and the known ones that are not, as `list_agents` says them.
    agents: Value,
}

fn permissions() -> Value {
    json!({
        "levels": {"read": "always", "write": "ask", "run": "ask", "connector": "read_only",
            "desktop": "never", "apple_read": "ask", "apple_change": "ask"},
        "grants": [
            {"kind": "run", "target": "ls -l", "atMs": 0},
            {"kind": "read", "target": "notes/pears.md", "atMs": 0},
        ],
        "conversationGrants": [{"kind": "write", "target": "notes/plums.md", "atMs": 0,
            "conversation": "c-b1-plums", "title": "Plum jam, three ways"}],
        "blocked": ["docs__delete_page"],
    })
}

fn agents() -> Value {
    json!({
        "agents": [{"label": "Scout agent", "command": ["scout-agent", "--acp"],
            "path": "/usr/local/bin/scout-agent",
            "adapter": {"name": "scout-agent", "version": "0.4.0", "used": true}}],
        "missing": [{"label": "Other agent", "install": "install-other-agent --global",
            "adapter": {"name": "other-agent", "version": null, "used": false}}],
    })
}

fn bot_of<'a>(bots: &'a mut [Value], id: &str) -> Option<&'a mut Value> {
    bots.iter_mut().find(|b| b["id"] == id)
}

/// The fields of a request that are the bot's own.
fn fields_of(request: &Value) -> impl Iterator<Item = (&String, &Value)> {
    request
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| !matches!(name.as_str(), "id" | "type" | "bot"))
}

/// Fills the bots with what a Settings screen reads (tool rounds, folder limit, a few icons and
/// colours), and has the service answer, and change, what a bot's Settings asks of it.
pub fn install(service: &Fixture) {
    service.change(|data| {
        for bot in &mut data.bots {
            bot["stepLimit"] = json!(30);
            bot["wholeDisk"] = json!(false);
            bot["network"] = json!(null);
            bot["searcher"] = json!("provider");
            bot["webSearch"] = json!(false);
            bot["makePictures"] = json!(true);
            bot["check"] = json!("off");
            bot["checkModel"] = json!("");
            bot["checkBot"] = json!("");
            bot["avatar"] = json!("");
            bot["instructions"] = json!("");
        }
        let mut set = |id: &str, fields: Value| {
            if let Some(bot) = bot_of(&mut data.bots, id) {
                for (name, value) in fields.as_object().into_iter().flatten() {
                    bot[name] = value.clone();
                }
            }
        };
        set(
            "b1",
            json!({"avatar": "sprout", "webSearch": true, "check": "bot", "checkBot": "b2",
                "instructions": "You look after the notes about the orchard. Keep them short, and group them by tree."}),
        );
        set("b2", json!({"avatar": "wrench", "searcher": "bate"}));
        set(
            "b3",
            json!({"agent": ["scout-agent", "--acp"], "avatar": "search", "searcher": "nobody",
                "instructions": "Looks things up and keeps short notes."}),
        );
        set("b4", json!({"browserTaken": true, "avatar": "shield"}));
        set(
            "b5",
            json!({"network": ["updates.example.net", "*.docs.example.net"], "avatar": "mail"}),
        );
    });
    let held = Arc::new(Mutex::new(Held {
        permissions: HashMap::new(),
        secrets: HashMap::new(),
        limits: HashMap::new(),
        spend_caps: HashMap::new(),
        agents: agents(),
    }));

    // The bot's own fields.
    for command in ["set_paused", "set_disk_access", "set_network", "set_bot"] {
        service.answer_with(command, move |data, request| {
            let id = request["bot"].as_str().unwrap_or_default().to_owned();
            if let Some(bot) = bot_of(&mut data.bots, &id) {
                for (name, value) in fields_of(request) {
                    bot[if name == "hosts" { "network" } else { name }] = value.clone();
                }
            }
            Reply {
                data: json!({}),
                then: vec![json!({"type": "bots_changed"})],
            }
        });
    }
    service.answer_with("set_agent", |data, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        if let Some(bot) = bot_of(&mut data.bots, &id)
            && let Some(fields) = bot.as_object_mut()
        {
            match &request["command"] {
                Value::Null => fields.remove("agent"),
                command => fields.insert("agent".to_owned(), command.clone()),
            };
        }
        Reply {
            data: json!({}),
            then: vec![json!({"type": "bots_changed"})],
        }
    });
    service.answer_with("set_bot_provider", |data, request| {
        let id = request["bot"].as_str().unwrap_or_default();
        if let Some(bot) = bot_of(&mut data.bots, id)
            && let Some(fields) = bot.as_object_mut()
        {
            match &request["providerId"] {
                Value::Null => fields.remove("providerId"),
                provider_id => fields.insert("providerId".to_owned(), provider_id.clone()),
            };
        }
        Reply {
            data: json!({}),
            then: vec![json!({"type": "bots_changed"})],
        }
    });
    service.answer_with("hand_back_browser", |data, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        if let Some(bot) = bot_of(&mut data.bots, &id) {
            bot["browserTaken"] = json!(false);
        }
        Reply {
            data: json!({}),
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
            then: vec![json!({"type": "bots_changed"})],
        }
    });
    service.answer_with("export_bot", |data, request| {
        let name = bot_of(&mut data.bots, request["bot"].as_str().unwrap_or_default())
            .and_then(|b| b["name"].as_str().map(str::to_lowercase))
            .unwrap_or_default();
        json!({"path": format!("/exports/bate-bot-{name}.batebot"),
            "warnings": ["Redacted API key in instructions"],
            "check": [{"name": "tracker", "command": "tracker-mcp --stdio"}]})
    });

    // What the bot may do.
    let (h, frame) = (
        Arc::clone(&held),
        |bot: &Value| json!({"type": "permissions_changed", "bot": bot}),
    );
    service.answer_with("get_permissions", move |_, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        let mut held = h.lock().expect("lock");
        held.permissions
            .entry(id)
            .or_insert_with(permissions)
            .clone()
    });
    // The newest first, as the service lists them.
    service.answer(
        "list_approvals",
        json!({"chainOk": true, "entries": [
            {"id": 3, "conversation": null, "at": 0, "kind": "run", "target": "git status",
                "decision": "allowed", "scope": "always", "answeredBy": "rule"},
            {"id": 2, "conversation": "c-b1-plums", "at": 0, "kind": "write",
                "target": "notes/plums.md", "decision": "denied", "scope": "once",
                "answeredBy": "device"},
            {"id": 1, "conversation": null, "at": 0, "kind": "read", "target": "notes/pears.md",
                "decision": "revoked", "scope": "always", "answeredBy": "window"},
        ]}),
    );
    let h = Arc::clone(&held);
    service.answer_with("set_permission", move |_, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        let mut held = h.lock().expect("lock");
        let all = held.permissions.entry(id).or_insert_with(permissions);
        all["levels"][request["kind"].as_str().unwrap_or_default()] = request["level"].clone();
        Reply {
            data: json!({}),
            then: vec![frame(&request["bot"])],
        }
    });
    let h = Arc::clone(&held);
    service.answer_with("delete_grant", move |_, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        let mut held = h.lock().expect("lock");
        let all = held.permissions.entry(id).or_insert_with(permissions);
        let list = if request.get("conversation").is_some() {
            "conversationGrants"
        } else {
            "grants"
        };
        if let Some(grants) = all[list].as_array_mut() {
            grants.retain(|g| {
                !(g["kind"] == request["kind"]
                    && g["target"] == request["target"]
                    && (request.get("conversation").is_none()
                        || g["conversation"] == request["conversation"]))
            });
        }
        Reply {
            data: json!({}),
            then: vec![frame(&request["bot"])],
        }
    });
    let h = Arc::clone(&held);
    service.answer_with("block_tool", move |_, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        let mut held = h.lock().expect("lock");
        let all = held.permissions.entry(id).or_insert_with(permissions);
        if let Some(blocked) = all["blocked"].as_array_mut() {
            blocked.retain(|t| *t != request["tool"]);
            if request["blocked"] == true {
                blocked.push(request["tool"].clone());
            }
        }
        Reply {
            data: json!({}),
            then: vec![frame(&request["bot"])],
        }
    });

    // Tokens.
    let h = Arc::clone(&held);
    service.answer_with("get_usage", move |_, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        let held = h.lock().expect("lock");
        let limit =
            held.limits.get(&id).cloned().unwrap_or_else(
                || json!({"day": 500_000, "month": 6_000_000, "stops": "unattended"}),
            );
        let cap = (held.spend_caps.get(&id).cloned()).unwrap_or_else(|| json!(200));
        json!({"today": {"input": 182_000, "cached": 120_000, "output": 6_400, "unreported": 0},
            "month": {"input": 2_900_000, "cached": 1_800_000, "output": 91_000, "unreported": 2},
            "limit": limit,
            "spend": {"todayCents": 112, "unpriced": 0, "dailyCapCents": cap}})
    });
    let h = Arc::clone(&held);
    service.answer_with("set_token_limit", move |_, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        let mut held = h.lock().expect("lock");
        held.spend_caps
            .insert(id.clone(), request["dailySpendCents"].clone());
        held.limits.insert(
            id,
            json!({"day": request["day"], "month": request["month"], "stops": request["stops"]}),
        );
        json!({})
    });

    // Secrets.
    let h = Arc::clone(&held);
    service.answer_with("list_secrets", move |_, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        let mut held = h.lock().expect("lock");
        let secrets = held
            .secrets
            .entry(id)
            .or_insert_with(|| vec![json!({"name": "portal-login", "site": "portal.example.net"})]);
        json!({"secrets": secrets})
    });
    let h = Arc::clone(&held);
    service.answer_with("put_secret", move |_, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        let name = request["name"].as_str().unwrap_or_default().to_owned();
        let site = request["site"].as_str().unwrap_or_default().to_owned();
        let mut held = h.lock().expect("lock");
        let secrets = held
            .secrets
            .entry(id)
            .or_insert_with(|| vec![json!({"name": "portal-login", "site": "portal.example.net"})]);
        secrets.retain(|s| s["name"] != name);
        secrets.push(json!({"name": name, "site": site}));
        Reply {
            data: json!({}),
            then: vec![json!({"type": "secrets_changed", "bot": request["bot"]})],
        }
    });
    let h = Arc::clone(&held);
    service.answer_with("remove_secret", move |_, request| {
        let id = request["bot"].as_str().unwrap_or_default().to_owned();
        if let Some(secrets) = h.lock().expect("lock").secrets.get_mut(&id) {
            secrets.retain(|s| s["name"] != request["name"]);
        }
        Reply {
            data: json!({}),
            then: vec![json!({"type": "secrets_changed", "bot": request["bot"]})],
        }
    });

    // Engines and their adapters.
    service.answer("get_chatgpt", json!({"signedIn": true}));
    let h = Arc::clone(&held);
    service.answer_with("list_agents", move |_, _| {
        h.lock().expect("lock").agents.clone()
    });
    let h = Arc::clone(&held);
    service.answer_with("preview_agent", move |_, request| {
        let installed = h.lock().expect("lock").agents["agents"][0]["adapter"]["version"].clone();
        if request["name"] == "other-agent" {
            return json!({"name": "other-agent", "description": "Lets Bate run the other agent's program.",
                "version": "1.0.2", "home": "https://example.net/other-agent", "installedVersion": null,
                "update": false, "packages": 5, "bytes": 9_100_000, "hosts": ["registry.example.net"],
                "node": 20, "runtime": null, "missing": "Node.js 20 or newer is not on this Mac."});
        }
        json!({"name": "scout-agent", "description": "Lets Bate run Scout's agent program.",
            "version": "0.4.1", "home": "https://example.net/scout-agent", "installedVersion": installed,
            "update": installed != "0.4.1", "packages": 3, "bytes": 4_200_000,
            "hosts": ["registry.example.net"], "node": 20,
            "runtime": {"path": "/usr/local/bin/node", "version": "22.1.0"}, "missing": null})
    });
    let h = Arc::clone(&held);
    service.answer_with("install_agent", move |_, request| {
        let mut held = h.lock().expect("lock");
        if request["name"] == "scout-agent" {
            let agent = &mut held.agents["agents"][0];
            agent["command"] = json!(["scout-agent", "--acp"]);
            agent["adapter"] =
                json!({"name": "scout-agent", "version": request["version"], "used": true});
        } else {
            held.agents["missing"][0]["adapter"]["version"] = request["version"].clone();
        }
        json!({"name": request["name"], "version": request["version"]})
    });
    let h = Arc::clone(&held);
    service.answer_with("remove_agent", move |_, request| {
        let mut held = h.lock().expect("lock");
        if request["name"] == "scout-agent" {
            // The agent itself is still there, without its adapter.
            let agent = &mut held.agents["agents"][0];
            agent["command"] = json!(["cli", "scout-agent"]);
            agent["adapter"] = json!({"name": "scout-agent", "version": null, "used": false});
        }
        json!({})
    });
}

/// The bots hold meetings recorded with Bate: one in a message that waits, one in a conversation,
/// and one whose conversation is gone.
pub fn recordings(service: &Fixture) {
    service.change(|data| {
        data.recordings = vec![
            "meeting-2026-06-02-090000.aac".to_owned(),
            "meeting-2026-11-27-140530.aac".to_owned(),
            "meeting-2026-11-30-101500.aac".to_owned(),
        ];
    });
    service.answer_with("list_recordings", |data, _| {
        let all: Vec<Value> = (data.recordings.iter())
            .map(|name| {
                let waits = name.contains("-11-30-");
                let conversation = name.contains("-11-27-").then_some("c-b1-plums");
                json!({"name": name, "bytes": 24_431_000, "conversation": conversation,
                    "waits": waits})
            })
            .collect();
        json!({"recordings": all})
    });
}
