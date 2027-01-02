//! What the made-up service says of add-ons: each bot's connectors and skills, the installed
//! workplaces, and the three lists of the catalog, with the changes the window makes to them
//! (the lists change, and the service says so as the real one does).

use crate::fixture::Data;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The 64 hex digits of an archive's hash, made up.
fn hash(digit: char) -> String {
    digit.to_string().repeat(64)
}

/// What the made-up service keeps of add-ons.
#[derive(Debug, Clone, Default)]
pub struct Addons {
    /// Each bot's connectors, as `list_connectors` says them.
    pub connectors: BTreeMap<String, Vec<Value>>,
    /// Each bot's skills, as `list_skills` says them.
    pub skills: BTreeMap<String, Vec<Value>>,
    /// Local skill folders found on this Mac (`discover_skills`).
    pub discovered: Vec<Value>,
    /// The installed workplaces; who has each on is read from the projects.
    pub workplaces: Vec<Value>,
    /// The installed bundles, as `list_plugins` says them.
    pub bundles: Vec<Value>,
    /// The catalog's lists by kind: `connectors`, `skills`, `workplaces`.
    pub catalog: BTreeMap<String, Vec<Value>>,
}

fn connector(name: &str, more: Value) -> Value {
    let mut c = json!({"name": name, "enabled": true,
        "transport": {"type": "http", "url": format!("https://{name}.example.net/mcp")}});
    for (k, v) in more.as_object().into_iter().flatten() {
        c[k] = v.clone();
    }
    c
}

const LINK_SAYS: &str = "Says when each bed of the orchard needs water, from the forecast.";
const LINK_COMMIT: &str = "4f1d0c6b2a9e8d7c6b5a49382716f5e4d3c2b1a0";
/// A commit of someone else's copy.
const LINK_FORK: &str = "9b2e7a1c5d8f4e3b6a7c8d9e0f1a2b3c4d5e6f70";

fn source_of(request: &Value) -> Value {
    let mut source = json!({"repository": request["repository"], "folder": request["folder"], "commit": request["commit"]});
    if source["commit"] == LINK_FORK {
        source["unverified"] = json!(true);
    }
    source
}

/// What is at a link: `orchard/tools` has several skills, and a commit of someone else's copy; `orchard/notes` has none, and takes a
/// while, so that a script can show the sheet as it waits.
fn skill_at_link(request: &Value) -> Result<Value, &'static str> {
    let link = text(request, "link");
    if link.contains("orchard/notes") {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        return Err("There is no skill in orchard/notes: it has no SKILL.md.");
    }
    if link.contains("orchard/empty") {
        return Err("There is no skill in orchard/empty: it has no SKILL.md.");
    }
    let fork = link.contains("orchard/tools/tree/");
    if fork || link.ends_with("orchard/tools") {
        let folders = [
            "skills/frost-watch",
            "skills/harvest-log",
            "skills/pruning-guide",
            "skills/watering-plan",
        ];
        let commit = if fork { LINK_FORK } else { LINK_COMMIT };
        let source = json!({"repository": "orchard/tools", "folder": "", "commit": commit});
        return Ok(json!({"source": source_of(&source),
            "choices": folders.map(|f| json!({"folder": f}))}));
    }
    let source = if link.is_empty() {
        source_of(request)
    } else {
        json!({"repository": "orchard/tools", "folder": "skills/watering-plan", "commit": LINK_COMMIT})
    };
    let guide = "---\nname: watering-plan\ndescription: Says when each bed of the orchard needs water, from the forecast.\n---\n\n# Watering plan\n\n1. Read `beds.csv`: one bed on each line, with its soil.\n2. Ask for the forecast of the next five days.\n3. Run `plan.sh` and say which beds need water, and when.\n\nNever open a valve yourself. Say which one, and let the person do it.\n";
    let script =
        "#!/bin/sh\n# Prints the beds that are dry.\nset -eu\nsort -t, -k2 beds.csv | head -n 5\n";
    Ok(json!({"source": source,
    "skill": {"name": last(text(&source, "folder")), "description": LINK_SAYS, "author": "Orchard Society"},
    "entries": 7, "bytes": 65_072, "sha256": hash('c'),
    "safetyWarnings": ["[medium] SKILL.md: hides text from the person (read it with\u{200b}out asking)"],
    "files": [
        {"path": "SKILL.md", "size": guide.len(), "text": guide},
        {"path": "beds.csv", "size": 41, "text": "north,sand\nsouth,clay\nwall,loam\npond,peat\n"},
        {"path": "bin/forecast", "size": 49_152, "runnable": true},
        {"path": "pictures/beds.png", "size": 15_360},
        {"path": "plan.sh", "size": script.len(), "text": script, "runnable": true},
    ]}))
}

fn skill(name: &str, description: &str, more: Value) -> Value {
    let mut s = json!({"name": name, "description": description, "enabled": true});
    for (k, v) in more.as_object().into_iter().flatten() {
        s[k] = v.clone();
    }
    s
}

/// The manifest of the made-up workplace `name`.
fn manifest(name: &str, version: &str) -> Value {
    let mut m = json!({"name": name, "version": version, "author": "Orchard Society",
    "description": match name {
        "field-notes" => "Keeps field notes and answers questions about them.",
        "tide-tables" => "Reads the tide tables and says when the harbour is passable.",
        "weather-station" => "Reads a weather station and keeps its readings.",
        _ => "A workplace made from a folder.",
    },
    "program": {"command": format!("{name}-server"), "args": ["--stdio"]},
    "needs": match name {
        "field-notes" => json!({"folders": ["notes"], "hosts": [], "commands": ["sort"]}),
        "weather-station" => json!({"folders": ["readings"], "hosts": ["station.example.net"], "commands": []}),
        _ => json!({"folders": [], "hosts": [], "commands": []}),
    }});
    if name == "weather-station" {
        m["downloads"] = json!([{"url": "https://downloads.example.net/station-data.tar.gz",
            "size": 18_000_000, "sha256": hash('d'), "dest": "data", "unpack": "tar.gz"}]);
    }
    m
}

fn workplace(name: &str, version: &str, more: Value) -> Value {
    let mut w = json!({"name": name, "version": version, "manifest": manifest(name, version),
        "skills": [], "roles": [], "changed": false, "usedBy": [], "archive": hash('a')});
    for (k, v) in more.as_object().into_iter().flatten() {
        w[k] = v.clone();
    }
    w
}

fn bundle(id: &str, name: &str, description: &str, hosts: &[&str], used_by: &[&str]) -> Value {
    json!({"id": id, "version": "1.0.0", "sha256": hash('e'), "enabled": true, "usedBy": used_by,
        "manifest": {"id": id, "name": name, "version": "1.0.0", "description": description,
            "author": "Orchard Society",
            "needs": {"hosts": hosts, "folders": [], "commands": [], "secrets": []}}})
}

impl Addons {
    /// What the pictures show: connectors that work, one that is not signed in, one that failed
    /// to start; skills, one of them off; a workplace in use, one whose files changed, and the
    /// catalog's three lists.
    pub fn sample() -> Addons {
        let docs_tools = [
            "docs__search_pages",
            "docs__read_page",
            "docs__create_page",
            "docs__delete_page",
        ];
        let mut a = Addons::default();
        a.connectors.insert(
            "b1".into(),
            vec![
                connector(
                    "docs",
                    json!({"oauth": true, "signedIn": true, "tools": 4, "toolNames": docs_tools,
                        "blocked": ["docs__delete_page"],
                        "readOnly": ["docs__search_pages", "docs__read_page"],
                        "toConfirm": ["docs__read_page"]}),
                ),
                connector(
                    "tracker",
                    json!({"transport": {"type": "stdio", "command": "tracker-mcp", "args": ["--stdio"]},
                        "tools": 2, "toolNames": ["tracker__list_issues", "tracker__comment"]}),
                ),
            ],
        );
        a.connectors.insert(
            "b2".into(),
            vec![connector("docs", json!({"oauth": true, "signedIn": false}))],
        );
        a.connectors.insert(
            "b3".into(),
            vec![connector("docs", json!({"oauth": true, "enabled": false}))],
        );
        a.connectors.insert(
            "b5".into(),
            vec![connector(
                "tracker",
                json!({"transport": {"type": "stdio", "command": "tracker-mcp", "args": ["--stdio"]},
                    "error": "the program was not found"}),
            )],
        );
        let pruning = "Explains when and how to prune each kind of tree.";
        let by = json!({"author": "Orchard Society"});
        a.skills.insert(
            "b1".into(),
            vec![
                skill("pruning-guide", pruning, by.clone()),
                skill(
                    "harvest-log",
                    "Keeps a dated log of each harvest.",
                    json!({"enabled": false, "author": "Orchard Society"}),
                ),
            ],
        );
        a.skills
            .insert("b2".into(), vec![skill("pruning-guide", pruning, by)]);
        a.skills.insert(
            "b3".into(),
            vec![skill(
                "jam-recipes",
                "Three ways to cook each fruit, with the times.",
                json!({}),
            )],
        );
        a.workplaces = vec![
            workplace(
                "field-notes",
                "1.2.0",
                json!({"skills": [{"name": "note-taking",
                    "description": "Writes one note for each source."}],
                    "roles": ["/srv/workplaces/field-notes/roles/scribe.md"]}),
            ),
            workplace("tide-tables", "0.9.0", json!({"changed": true})),
        ];
        a.bundles = vec![
            bundle(
                "press-notes",
                "Press Notes",
                "Keeps what the cider press did each day.",
                &[],
                &[],
            ),
            bundle(
                "weather-kit",
                "Weather Kit",
                "Reads the forecast for the orchard.",
                &["weather.example.net"],
                &["b1", "b2"],
            ),
        ];
        a.bundles[0]["enabled"] = json!(false);
        a.catalog.insert(
            "connectors".into(),
            vec![
                json!({"name": "calendar", "description": "Reads and adds calendar events.",
                    "author": "Orchard Society", "home": "https://example.net/calendar",
                    "transport": {"type": "http", "url": "https://calendar.example.net/mcp"},
                    "oauth": true}),
                json!({"name": "files", "description": "Reads the files in a folder it is given.",
                    "home": "https://example.net/files",
                    "transport": {"type": "stdio", "command": "npx", "args": ["files-mcp", "--root"]},
                    "fill": ["the folder it may read"]}),
                json!({"name": "github", "description": "Reads and writes the issues of a repository.",
                    "author": "Orchard Society", "home": "https://example.net/issues",
                    "transport": {"type": "http", "url": "https://issues.example.net/mcp/"},
                    "token": {"name": "Personal access token", "url": "https://example.net/token"}}),
            ],
        );
        a.catalog.insert(
            "skills".into(),
            vec![
                json!({"name": "frost-watch", "author": "Orchard Society",
                    "description": "Reads the frost forecast and says which trees to cover.",
                    "size": 2400, "sha256": hash('1')}),
                json!({"name": "graft-notes",
                    "description": "Keeps a note for each graft: the stock, the scion and the date.",
                    "size": 5300, "sha256": hash('2')}),
            ],
        );
        a.catalog.insert(
            "workplaces".into(),
            vec![
                json!({"name": "field-notes", "author": "Orchard Society", "version": "1.3.0",
                    "description": "Keeps field notes and answers questions about them.",
                    "size": 90_000, "sha256": hash('b')}),
                json!({"name": "tide-tables", "author": "Orchard Society", "version": "0.9.0",
                    "description": "Reads the tide tables and says when the harbour is passable.",
                    "size": 41_000, "sha256": hash('a')}),
                json!({"name": "weather-station", "version": "0.4.0",
                    "description": "Reads a weather station and keeps its readings.",
                    "size": 120_000, "sha256": hash('c')}),
            ],
        );
        a
    }
}

fn text<'a>(request: &'a Value, field: &str) -> &'a str {
    request[field].as_str().unwrap_or_default()
}

fn named<'a>(list: &'a mut [Value], name: &str) -> Option<&'a mut Value> {
    list.iter_mut().find(|v| v["name"] == name)
}

/// The last part of a path.
fn last(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

/// The answer to `command` if it is about add-ons (`None`: it is not), and the frames the service
/// sends after it.
pub fn answer(
    data: &mut Data,
    command: &str,
    request: &Value,
    frames: &mut Vec<Value>,
) -> Option<Result<Value, &'static str>> {
    let bot = text(request, "bot").to_owned();
    let name = text(request, "name").to_owned();
    let a = &mut data.addons;
    Some(Ok(match command {
        "list_connectors" => {
            json!({"connectors": a.connectors.get(&bot).cloned().unwrap_or_default()})
        }
        "list_claude_connectors" => json!({"problems": [], "connectors": [
            {"id": "c1", "name": "blender", "from": ["the Claude app", "Claude Code"],
                "address": "uvx blender-mcp", "keys": [], "oauth": false},
            {"id": "c2", "name": "docs", "from": ["Claude Code"],
                "address": "https://docs.example.net/mcp", "keys": [], "oauth": true},
            {"id": "c3", "name": "shop-orders", "from": ["Claude Code, for ~/work/shop"],
                "address": "npx -y orders-mcp --folder \"/Users/me/My orders\"", "keys": ["ORDERS_REGION", "ORDERS_TOKEN"], "oauth": false},
            {"id": "c4", "name": "tickets", "from": ["Claude Code"], "address": "", "keys": [], "oauth": false,
                "off": "Its server speaks SSE, an older way that Bate does not. Look for its newer address."},
            {"id": "c5", "name": "ledger", "from": ["the Claude app"], "address": "", "keys": [], "oauth": false,
                "off": "A key may stand in its command or address, which Bate does not keep in the Keychain. Move the key to its environment or a header in Claude's settings, or add it with New connector."},
        ]}),
        "add_claude_connector" => {
            let name = match text(request, "connector") {
                "c1" => "blender",
                "c2" => "docs",
                _ => "shop-orders",
            };
            a.connectors.entry(bot.clone()).or_default().push(json!({"name": name,
                "enabled": true, "transport": {"type": "stdio", "command": name, "args": [], "env": {}}}));
            json!({"name": name})
        }
        "set_connector" => {
            let list = a.connectors.entry(bot.clone()).or_default();
            let mut next = request["connector"].clone();
            if let Some(old) = named(list, next["name"].as_str().unwrap_or_default()) {
                for kept in [
                    "signedIn",
                    "tools",
                    "toolNames",
                    "blocked",
                    "readOnly",
                    "toConfirm",
                    "error",
                ] {
                    if !old[kept].is_null() {
                        next[kept] = old[kept].clone();
                    }
                }
                *old = next.clone();
            } else {
                list.push(next.clone());
            }
            frames.push(json!({"type": "connectors_changed", "bot": bot}));
            json!({"connector": next})
        }
        "delete_connector" => {
            a.connectors
                .entry(bot.clone())
                .or_default()
                .retain(|c| c["name"] != name.as_str());
            frames.push(json!({"type": "connectors_changed", "bot": bot}));
            json!({})
        }
        "retry_connector" => {
            if let Some(c) = named(a.connectors.entry(bot.clone()).or_default(), &name)
                && let Some(obj) = c.as_object_mut()
            {
                obj.remove("error");
                obj.remove("health");
                obj.remove("consecutiveFailures");
                obj.remove("retryAfterMs");
            }
            frames.push(json!({"type": "connectors_changed", "bot": bot}));
            json!({"name": name, "queued": true})
        }
        "list_plugins" => {
            let running: Vec<&Value> = (a.bundles.iter())
                .filter(|b| b["enabled"] == true)
                .map(|b| &b["id"])
                .collect();
            json!({"plugins": a.bundles, "running": running, "runningCount": running.len()})
        }
        "set_plugin_enabled" | "remove_plugin" => {
            let Some(at) = a.bundles.iter().position(|b| b["id"] == request["plugin"]) else {
                return Some(Err("no such plugin"));
            };
            frames.push(json!({"type": "plugins_changed"}));
            if command == "remove_plugin" {
                json!({"detachedFrom": a.bundles.remove(at)["usedBy"]})
            } else {
                a.bundles[at]["enabled"] = request["enabled"].clone();
                json!({})
            }
        }
        "list_recipes" => json!({"recipes": []}),
        "sign_in_connector" => json!({"url": format!("https://{name}.example.net/sign-in")}),
        "sign_out_connector" => {
            if let Some(c) = named(a.connectors.entry(bot.clone()).or_default(), &name) {
                c["signedIn"] = json!(false);
            }
            frames.push(json!({"type": "connectors_changed", "bot": bot}));
            json!({})
        }
        "confirm_read_tools" => {
            let tools = request["tools"].as_array().cloned().unwrap_or_default();
            for c in a.connectors.entry(bot.clone()).or_default() {
                if let Some(left) = c["toConfirm"].as_array() {
                    let left: Vec<Value> = left
                        .iter()
                        .filter(|t| !tools.contains(t))
                        .cloned()
                        .collect();
                    if left.is_empty() {
                        c.as_object_mut().map(|o| o.remove("toConfirm"));
                    } else {
                        c["toConfirm"] = json!(left);
                    }
                }
            }
            frames.push(json!({"type": "connectors_changed", "bot": bot}));
            json!({})
        }
        "block_tool" => {
            let tool = request["tool"].clone();
            for c in a.connectors.entry(bot.clone()).or_default() {
                if tool.as_str().is_some_and(|t| {
                    t.starts_with(&format!("{}__", c["name"].as_str().unwrap_or_default()))
                }) {
                    let mut blocked: Vec<Value> =
                        c["blocked"].as_array().cloned().unwrap_or_default();
                    blocked.retain(|t| *t != tool);
                    if request["blocked"] == true {
                        blocked.push(tool.clone());
                    }
                    c["blocked"] = json!(blocked);
                }
            }
            frames.push(json!({"type": "connectors_changed", "bot": bot}));
            json!({})
        }
        "list_skills" => json!({"skills": a.skills.get(&bot).cloned().unwrap_or_default()}),
        "find_files" => {
            let query = request["query"].as_str().unwrap_or_default().to_lowercase();
            let all = [
                ("report.md", "orchard/docs", false),
                ("reports", "orchard", true),
                (
                    "rows of the spring report, sorted.csv",
                    "orchard/figures/2027",
                    false,
                ),
                ("notes.md", "Its own folder", false),
            ];
            let files: Vec<Value> = (all.iter())
                .filter(|(name, folder, _)| format!("{folder}/{name}").contains(&query))
                .map(|(name, folder, dir)| {
                    json!({"path": format!("/Users/sam/{folder}/{name}"), "name": name,
                        "folder": folder, "isDir": dir})
                })
                .collect();
            json!({"files": files})
        }
        "discover_skills" => json!({"skills": a.discovered.clone()}),
        "start_recording" => {
            if let Some(b) = data.bots.iter_mut().find(|b| b["id"] == bot) {
                b["recording"] = json!(true);
            }
            frames.push(json!({"type": "bots_changed"}));
            json!({"recording": true, "bot": bot})
        }
        "stop_recording" => {
            if let Some(b) = data.bots.iter_mut().find(|b| b["id"] == bot) {
                b["recording"] = json!(false);
            }
            frames.push(json!({"type": "bots_changed"}));
            json!({
                "name": "recorded-workflow",
                "description": "Repeatable browser workflow recorded in Bate.",
                "steps": 2,
                "markdown": "---\nname: recorded-workflow\ndescription: Repeatable browser workflow recorded in Bate.\n---\n\n1. Open `https://example.com`.\n2. Click button \"Go\".\n"
            })
        }
        "save_recorded_skill" => {
            let list = a.skills.entry(bot.clone()).or_default();
            if !list.iter().any(|s| s["name"] == "recorded-workflow") {
                list.push(json!({
                    "name": "recorded-workflow",
                    "description": "Repeatable browser workflow recorded in Bate.",
                    "enabled": true,
                }));
            }
            frames.push(json!({"type": "skills_changed", "bot": bot}));
            json!({"skill": {"name": "recorded-workflow", "description": "Repeatable browser workflow recorded in Bate."}})
        }
        "save_skill" => {
            let list = a.skills.entry(bot.clone()).or_default();
            if named(list, &name).is_some() {
                return Some(Err("the bot has a skill of that name; choose another name"));
            }
            let skill = json!({
                "name": name, "description": request["description"], "enabled": true,
            });
            list.push(skill.clone());
            frames.push(json!({"type": "skills_changed", "bot": bot}));
            json!({"skill": skill})
        }
        "set_skill_enabled" => {
            match named(a.skills.entry(bot.clone()).or_default(), &name) {
                Some(s) => s["enabled"] = request["enabled"].clone(),
                None => return Some(Err("no such skill")),
            }
            frames.push(json!({"type": "skills_changed", "bot": bot}));
            json!({})
        }
        "delete_skill" => {
            let list = a.skills.entry(bot.clone()).or_default();
            let before = list.len();
            list.retain(|s| s["name"] != name.as_str());
            if list.len() == before {
                return Some(Err("no such skill"));
            }
            frames.push(json!({"type": "skills_changed", "bot": bot}));
            json!({})
        }
        "preview_skill" => {
            if let Some(from) = request["fromBot"].as_str() {
                let found = a
                    .skills
                    .get(from)
                    .and_then(|l| l.iter().find(|s| s["name"] == name.as_str()));
                match found {
                    Some(s) => {
                        json!({"skill": {"name": s["name"], "description": s["description"], "author": s["author"]},
                        "entries": 3, "bytes": 2400})
                    }
                    None => return Some(Err("no such skill")),
                }
            } else {
                let folder = last(text(request, "path"));
                if folder.is_empty() {
                    return Some(Err("there is no SKILL.md in that folder"));
                }
                let mut found = json!({"skill": {"name": folder, "description": "Made from a folder."}, "entries": 4, "bytes": 3_600});
                if folder == "storm-watch" {
                    found["safetyWarnings"] =
                        json!(["SKILL.md: words that are not shown, on line 12"]);
                }
                found
            }
        }
        "install_skill" => {
            let new = if let Some(from) = request["fromBot"].as_str() {
                let found = a
                    .skills
                    .get(from)
                    .and_then(|l| l.iter().find(|s| s["name"] == name.as_str()));
                let Some(mut copy) = found.cloned() else {
                    return Some(Err("no such skill"));
                };
                if copy["source"].is_null() {
                    copy["enabled"] = json!(true);
                }
                copy
            } else {
                skill(
                    last(text(request, "path")),
                    "Made from a folder.",
                    json!({}),
                )
            };
            let list = a.skills.entry(bot.clone()).or_default();
            list.retain(|s| s["name"] != new["name"]);
            list.push(new.clone());
            frames.push(json!({"type": "skills_changed", "bot": bot}));
            json!({"skill": {"name": new["name"]}})
        }
        "preview_skill_link" => match skill_at_link(request) {
            Ok(found) => found,
            Err(why) => return Some(Err(why)),
        },
        "install_skill_link" => {
            let list = a.skills.entry(bot.clone()).or_default();
            let name = last(text(request, "folder")).to_owned();
            list.retain(|s| s["name"] != name.as_str());
            list.push(skill(
                &name,
                LINK_SAYS,
                json!({"enabled": false, "source": source_of(request)}),
            ));
            frames.push(json!({"type": "skills_changed", "bot": bot}));
            json!({"skill": {"name": name}})
        }
        "preview_skill_catalog" => {
            let Some(entry) = a
                .catalog
                .get("skills")
                .and_then(|l| l.iter().find(|s| s["name"] == name.as_str()))
            else {
                return Some(Err("no such catalog entry"));
            };
            json!({"skill": {"name": entry["name"], "description": entry["description"], "author": entry["author"]},
                "entries": 3, "bytes": entry["size"],
                "entry": {"sha256": entry["sha256"], "author": entry["author"]}})
        }
        "install_skill_catalog" => {
            let Some(entry) = a
                .catalog
                .get("skills")
                .and_then(|l| l.iter().find(|s| s["name"] == name.as_str()))
                .cloned()
            else {
                return Some(Err("no such catalog entry"));
            };
            if entry["sha256"] != request["sha256"] {
                return Some(Err("the list pins another archive now"));
            }
            let list = a.skills.entry(bot.clone()).or_default();
            list.retain(|s| s["name"] != name.as_str());
            list.push(skill(
                &name,
                entry["description"].as_str().unwrap_or_default(),
                json!({"author": entry["author"]}),
            ));
            frames.push(json!({"type": "skills_changed", "bot": bot}));
            json!({"skill": {"name": name}})
        }
        "list_workplaces" => {
            let mut all = a.workplaces.clone();
            for w in &mut all {
                let on: Vec<Value> = data
                    .projects
                    .iter()
                    .filter(|p| p["workplace"] == w["name"])
                    .map(|p| p["id"].clone())
                    .collect();
                w["usedBy"] = json!(on);
            }
            json!({"workplaces": all})
        }
        "preview_workplace" => {
            let folder = last(text(request, "path")).to_owned();
            if folder.is_empty() {
                return Some(Err("there is no workplace.json in that folder"));
            }
            let m = manifest(&folder, "0.1.0");
            let (bytes, hosts) = downloads_of(&m);
            json!({"manifest": m, "downloadBytes": bytes, "hosts": hosts})
        }
        "install_workplace" => {
            let folder = last(text(request, "path")).to_owned();
            let m = manifest(&folder, "0.1.0");
            if m["downloads"].is_array() && request["download"] != true {
                return Some(Err("the downloads were not agreed to"));
            }
            a.workplaces.retain(|w| w["name"] != folder.as_str());
            let w = workplace(&folder, "0.1.0", json!({"archive": null}));
            a.workplaces.push(w.clone());
            frames.push(json!({"type": "workplaces_changed"}));
            json!({"workplace": w})
        }
        "approve_workplace" => {
            match named(&mut a.workplaces, &name) {
                Some(w) => w["changed"] = json!(false),
                None => return Some(Err("no such workplace")),
            }
            frames.push(json!({"type": "workplaces_changed"}));
            json!({})
        }
        "remove_workplace" => {
            let used = data
                .projects
                .iter()
                .any(|p| p["workplace"] == name.as_str());
            if used && request["force"] != true {
                return Some(Err("a project has it on"));
            }
            for p in &mut data.projects {
                if p["workplace"] == name.as_str() {
                    p.as_object_mut().map(|o| o.remove("workplace"));
                }
            }
            a.workplaces.retain(|w| w["name"] != name.as_str());
            frames.push(json!({"type": "workplaces_changed"}));
            json!({})
        }
        "list_catalog" => {
            let kind = request["kind"].as_str().unwrap_or("workplaces");
            let mut entries = a.catalog.get(kind).cloned().unwrap_or_default();
            if kind == "workplaces" {
                for e in &mut entries {
                    let here = a.workplaces.iter().find(|w| w["name"] == e["name"]);
                    e["installedVersion"] = here.map_or(Value::Null, |w| w["version"].clone());
                    e["update"] = json!(here.is_some_and(|w| w["archive"] != e["sha256"]));
                }
            }
            json!({"catalog": entries})
        }
        "preview_catalog" => {
            let Some(entry) = a
                .catalog
                .get("workplaces")
                .and_then(|l| l.iter().find(|e| e["name"] == name.as_str()))
            else {
                return Some(Err("no such catalog entry"));
            };
            let version = entry["version"].as_str().unwrap_or("0").to_owned();
            let m = manifest(&name, &version);
            let (bytes, hosts) = downloads_of(&m);
            let downloads: Vec<Value> = m["downloads"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|d| json!({"dest": d["dest"], "size": d["size"]}))
                .collect();
            let installed = a.workplaces.iter().any(|w| w["name"] == name.as_str());
            let (folders, commands) = if installed {
                (json!([]), json!([]))
            } else {
                (
                    m["needs"]["folders"].clone(),
                    m["needs"]["commands"].clone(),
                )
            };
            json!({"entry": {"version": version, "sha256": entry["sha256"], "author": entry["author"]},
                "manifest": m, "downloadBytes": bytes, "hosts": hosts,
                "newly": {"folders": folders, "hosts": hosts, "commands": commands, "downloads": downloads}})
        }
        "install_catalog" => {
            let Some(entry) = a
                .catalog
                .get("workplaces")
                .and_then(|l| l.iter().find(|e| e["name"] == name.as_str()))
                .cloned()
            else {
                return Some(Err("no such catalog entry"));
            };
            if entry["sha256"] != request["sha256"] {
                return Some(Err("the catalog lists another archive now"));
            }
            let version = entry["version"].as_str().unwrap_or("0").to_owned();
            if manifest(&name, &version)["downloads"].is_array() && request["download"] != true {
                return Some(Err("the downloads were not agreed to"));
            }
            a.workplaces.retain(|w| w["name"] != name.as_str());
            let w = workplace(&name, &version, json!({"archive": entry["sha256"]}));
            a.workplaces.push(w.clone());
            frames.push(json!({"type": "workplaces_changed"}));
            json!({"workplace": w})
        }
        "set_project" => {
            let project = request["project"].clone();
            let wanted = project["workplace"].as_str().map(str::to_owned);
            if let Some(wanted) = &wanted {
                match a.workplaces.iter().find(|w| w["name"] == wanted.as_str()) {
                    None => return Some(Err("that workplace is not installed")),
                    Some(w) if w["changed"] == true => {
                        return Some(Err("its files changed since they were approved"));
                    }
                    Some(_) => {}
                }
                if !project["connector"].is_null() {
                    return Some(Err("a project has a workplace or a connector, not both"));
                }
            }
            match data.projects.iter_mut().find(|p| p["id"] == project["id"]) {
                Some(p) => *p = project.clone(),
                None => return Some(Err("no such project")),
            }
            frames.push(json!({"type": "projects_changed"}));
            json!({"project": project})
        }
        _ => return None,
    }))
}

/// The bytes the downloads of a manifest fetch, and the hosts they come from.
fn downloads_of(manifest: &Value) -> (i64, Vec<String>) {
    let mut bytes = 0;
    let mut hosts = Vec::new();
    for d in manifest["downloads"].as_array().into_iter().flatten() {
        bytes += d["size"].as_i64().unwrap_or(0);
        let host = d["url"]
            .as_str()
            .and_then(|u| u.split("://").nth(1))
            .and_then(|r| r.split('/').next())
            .unwrap_or_default()
            .to_owned();
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    (bytes, hosts)
}
