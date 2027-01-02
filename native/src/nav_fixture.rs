//! What the made-up service says to what the sidebar, the palette and the page for a new bot ask:
//! making a bot, setting its purpose and icon, pausing one bot or all, putting the bots in
//! another order, and reading a bot file and making a bot from it. The service says `bots_changed`
//! after each change, as the real one does. A test that needs a refusal makes one with
//! `Fixture::refuse`.

use crate::fixture::{Data, day_start};
use serde_json::{Value, json};

/// The hash the made-up bot file has: the import must be of the file that was shown.
pub const FILE_HASH: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

/// What the made-up bot file at `path` holds; one whose name ends in `-check` has parts to look at.
fn preview(path: &str) -> Value {
    let warnings: &[&str] = if path.trim_end_matches(".bate-bot").ends_with("-check") {
        &[
            "Hidden or reordering Unicode characters in instructions",
            "Connector `wiki` runs `sh`",
        ]
    } else {
        &[]
    };
    json!({
        "name": "Pip",
        "instructionsLength": 120,
        "instructionsPreview": "You keep the notes of the orchard in order. Each morning you read what is new, and say what changed.",
        "skills": [
            {"name": "tidy-notes", "description": "Keeps notes in order.", "files": 1, "runsScripts": false},
            {"name": "fetch-page", "description": "Reads a web page.", "author": "Ada", "files": 2, "runsScripts": true}
        ],
        "routines": [
            {"name": "Morning round", "webhook": false, "chat": true,
                "schedule": {"frequency": "daily", "interval": 1, "time": "08:00"}}
        ],
        "notes": 3,
        "connectors": [{"name": "wiki", "address": "https://wiki.example.net/mcp"}],
        "warnings": warnings,
        "sha256": FILE_HASH
    })
}

/// A bot the service just made: no project, no instructions.
fn made(data: &Data, name: &str) -> Value {
    json!({"id": format!("b{}", data.bots.len() + 1), "name": name, "color": "",
        "createdAt": day_start(), "model": "model-one"})
}

/// The reply to `command`, or none when it is not one of these.
pub fn answer(
    data: &mut Data,
    command: &str,
    request: &Value,
    frames: &mut Vec<Value>,
) -> Option<Result<Value, &'static str>> {
    let changed = json!({"type": "bots_changed"});
    Some(Ok(match command {
        "create_bot" => {
            let bot = made(data, request["name"].as_str().unwrap_or_default());
            data.bots.push(bot.clone());
            frames.push(changed);
            json!({"bot": bot})
        }
        "list_instruction_versions" => json!({"versions": [
            {"version": 3, "atMs": 1_783_000_000_000_i64, "text": "Be brief.\n",
                "diff": "@@ -1,1 +1,2 @@\n-Be brief.\n+Be brief, and say where each fact is from.\n+Ask before you change a file.\n"},
            {"version": 2, "atMs": null, "text": "Help me.\n",
                "diff": "@@ -1,1 +1,2 @@\n-Help me.\n+Be brief, and say where each fact is from.\n+Ask before you change a file.\n"},
        ]}),
        "restore_instructions" => {
            let bot = data.bots.iter_mut().find(|b| b["id"] == request["bot"])?;
            bot["instructions"] = json!("Be brief.\n");
            frames.push(changed);
            json!({})
        }
        "set_bot" => {
            let target = request["bot"].as_str().unwrap_or_default();
            if let Some(bot) = data.bots.iter_mut().find(|b| b["id"] == target) {
                for (key, value) in request.as_object().into_iter().flatten() {
                    if !["id", "type", "bot"].contains(&key.as_str()) {
                        bot[key] = value.clone();
                    }
                }
            }
            frames.push(changed);
            json!({})
        }
        "set_paused" => {
            let paused = request["paused"].as_bool().unwrap_or(false);
            let only = request["bot"].as_str();
            for bot in &mut data.bots {
                if only.is_none_or(|id| bot["id"] == id) {
                    bot["paused"] = json!(paused);
                }
            }
            frames.push(changed);
            json!({})
        }
        "order_bots" => {
            let order: Vec<&str> = request["bots"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            data.bots
                .sort_by_key(|b| order.iter().position(|id| b["id"] == *id));
            frames.push(changed);
            json!({})
        }
        "preview_bot_file" => preview(request["path"].as_str().unwrap_or_default()),
        "copy_bot" => {
            let mut bot = made(data, request["name"].as_str().unwrap_or_default());
            let first = data.bots.iter().find(|b| b["id"] == request["bot"]);
            let text = first.and_then(|b| b["instructions"].as_str());
            bot["instructions"] = json!(text.unwrap_or_default());
            data.bots.push(bot.clone());
            frames.push(changed);
            json!({"bot": bot, "missing": ["docs"], "warnings": []})
        }
        "import_bot" => {
            if request["sha256"] != FILE_HASH {
                return Some(Err("the file is not the one that was shown"));
            }
            let bot = made(data, "Pip");
            data.bots.push(bot.clone());
            frames.push(changed);
            json!({"bot": bot})
        }
        _ => return None,
    }))
}
