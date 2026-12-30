//! End-to-end headless GUI and RPC tests for all 7 Wave 2B power panels in `native/`:
//! 1. Provider profile CRUD (`set_provider_profile`, `delete_provider_profile`)
//! 2. Fast-model & auto-route fast (`set_bot` `fastModel`, `autoRouteFast`)
//! 3. Routine dry-run, notepad & outputSchema (`test_routine`, `get_routine_notepad`,
//!    `set_routine_notepad`, `set_routine` `outputSchema`)
//! 4. Memory FTS search UI (`search_memory`)
//! 5. Direct secret vault add (`put_secret`) with immediate secret buffer wiping
//! 6. Connector retry (`retry_connector`) & Briefs History (`list_briefs`, `act_brief`)
//! 7. Bundles & Recipes panel (`list_plugins`, `preview_plugin`, `install_plugin`,
//!    `list_recipes`, `install_recipe`)

#![cfg(feature = "gui")]

mod support;

use native::app::{App, Screen, picture_now};
use native::bot_settings_made_up;
use native::botpages_made_up;
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::settings;
use native::window::{runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use support::*;

fn idle(w: &mut World) {
    settle(&mut w.rt, |a| a.state.idle());
    w.rt.finish_rows();
}

fn fields_of(frame: &Value) -> Value {
    let mut map = frame.as_object().cloned().unwrap_or_default();
    map.remove("id");
    map.remove("type");
    Value::Object(map)
}

fn choose_select(w: &mut World, key: &str, label: &str) {
    press(w, key);
    let tree = w.rt.tree();
    let item = find(&tree, &|n| {
        n["role"] == "option" && n["label"].as_str() == Some(label)
    })
    .unwrap_or_else(|| panic!("option `{label}` not found for select `{key}`"));
    let item_key = item["key"].as_str().expect("option key").to_owned();
    press(w, &item_key);
}

#[test]
fn provider_profile_crud_sends_set_and_delete_and_wipes_key_buffer() {
    let mut w = world();
    let profiles = Arc::new(Mutex::new(Vec::<Value>::new()));

    let p_list = Arc::clone(&profiles);
    w.service.answer_with(
        "list_providers",
        move |_, _| json!({"providers": *p_list.lock().expect("lock")}),
    );
    let p_set = Arc::clone(&profiles);
    w.service
        .answer_with("set_provider_profile", move |_, req| {
            let mut list = p_set.lock().expect("lock");
            let id = req["providerId"].as_str().unwrap_or_default().to_owned();
            let had_key = list
                .iter()
                .find(|p| p["id"] == id)
                .and_then(|p| p["hasKey"].as_bool())
                .unwrap_or(false);
            let has_key = req
                .get("apiKey")
                .and_then(Value::as_str)
                .map(|s| !s.is_empty())
                .unwrap_or(had_key);
            let saved = json!({
                "id": id,
                "name": req["name"],
                "url": req["url"],
                "defaultModel": req["defaultModel"],
                "hasKey": has_key,
            });
            list.retain(|p| p["id"] != saved["id"]);
            list.push(saved.clone());
            json!({"provider": saved})
        });
    let p_del = Arc::clone(&profiles);
    w.service
        .answer_with("delete_provider_profile", move |_, req| {
            let id = req["providerId"].as_str().unwrap_or_default();
            p_del.lock().expect("lock").retain(|p| p["id"] != id);
            json!({})
        });

    press(&mut w, "settings");
    category(&mut w, "model");
    idle(&mut w);

    // 1. Create profile with masked API key.
    press(&mut w, "settings-provider-add");
    assert!(has_key(&mut w.rt, "settings-provider-form"));
    type_into(&mut w, settings::PROFILE_ID, "local-gpu");
    type_into(&mut w, settings::PROFILE_NAME, "Local GPU");
    type_into(&mut w, settings::PROFILE_URL, "http://127.0.0.1:1234/v1");
    type_into(&mut w, settings::PROFILE_MODEL, "fast-7b");
    let made_up_key = format!("tok-{}", 81234);
    type_into(&mut w, settings::PROFILE_KEY_INPUT, &made_up_key);
    press(&mut w, "settings-provider-save");
    idle(&mut w);
    // The typed key is wiped once the save succeeded and the form closed.
    assert!(
        w.rt.state().settings.profile_api_key.is_empty(),
        "profile API key buffer must be cleared after a successful save"
    );

    let set_reqs = requests_of(&w.service, "set_provider_profile");
    assert_eq!(set_reqs.len(), 1);
    assert_eq!(
        fields_of(&set_reqs[0]),
        json!({
            "providerId": "local-gpu",
            "name": "Local GPU",
            "url": "http://127.0.0.1:1234/v1",
            "defaultModel": "fast-7b",
            "apiKey": made_up_key,
        })
    );
    assert!(shows(&mut w.rt, "Local GPU"));
    assert!(shows(&mut w.rt, "http://127.0.0.1:1234/v1 · fast-7b"));
    assert!(
        !shows(&mut w.rt, &made_up_key),
        "raw API key must never appear in UI tree"
    );

    // 2. Edit profile without re-entering API key (omits `apiKey` to preserve saved key).
    press(&mut w, "settings-provider-edit-local-gpu");
    assert!(has_key(&mut w.rt, "settings-provider-form"));
    w.rt.update(|app, _| app.forms.set(settings::PROFILE_NAME, "Local GPU Updated"));
    press(&mut w, "settings-provider-save");
    idle(&mut w);
    let set_reqs = requests_of(&w.service, "set_provider_profile");
    assert_eq!(set_reqs.len(), 2);
    assert_eq!(set_reqs[1]["name"], "Local GPU Updated");
    assert!(set_reqs[1].get("apiKey").is_none());
    assert!(shows(&mut w.rt, "Local GPU Updated"));

    // 3. Delete profile.
    press(&mut w, "settings-provider-delete-local-gpu");
    idle(&mut w);
    let del_reqs = requests_of(&w.service, "delete_provider_profile");
    assert_eq!(del_reqs.len(), 1);
    assert_eq!(fields_of(&del_reqs[0]), json!({"providerId": "local-gpu"}));
    assert!(!has_key(&mut w.rt, "settings-provider-profile-local-gpu"));
}

#[test]
fn bot_settings_fast_model_auto_route_and_direct_secret_put_work_and_wipe_secret() {
    let service = Fixture::start(Data::sample());
    bot_settings_made_up::install(&service);
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        Some("b1"),
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, native::window::picture_ready);
    let mut w = World { rt, service };

    go_page(&mut w, SETTINGS_PAGE);
    idle(&mut w);

    // 1. Pick fastModel from list -> sends set_bot { bot, fastModel }.
    let fast_key = "bot:b1:fast-model";
    choose_select(&mut w, fast_key, "model-two");
    idle(&mut w);
    let set_bots = requests_of(&w.service, "set_bot");
    assert_eq!(
        fields_of(set_bots.last().expect("set_bot")),
        json!({"bot": "b1", "fastModel": "model-two"})
    );
    assert_eq!(
        w.rt.state().bot().and_then(|b| b.fast_model.as_deref()),
        Some("model-two")
    );

    // 1b. Enter a custom fastModel -> sends set_bot { bot, fastModel }.
    choose_select(&mut w, fast_key, "Custom…");
    w.rt.update(|app, _| app.forms.set("bot:b1:fast-model-custom", "model-fast"));
    press(&mut w, "bot:b1:save-fast-model");
    idle(&mut w);
    let set_bots = requests_of(&w.service, "set_bot");
    assert_eq!(
        fields_of(set_bots.last().expect("set_bot")),
        json!({"bot": "b1", "fastModel": "model-fast"})
    );
    assert_eq!(
        w.rt.state().bot().and_then(|b| b.fast_model.as_deref()),
        Some("model-fast")
    );

    // 2. Toggle autoRouteFast -> sends set_bot { bot, autoRouteFast: true }.
    press(&mut w, "bot:b1:auto-route-fast");
    idle(&mut w);
    let set_bots = requests_of(&w.service, "set_bot");
    assert_eq!(
        fields_of(set_bots.last().expect("set_bot")),
        json!({"bot": "b1", "autoRouteFast": true})
    );
    assert!(w.rt.state().bot().is_some_and(|b| b.auto_route_fast));

    // 3. Direct Secret Vault Add (`put_secret`) with masked field and zeroed/cleared buffer.
    press(&mut w, "bot:b1:secret-add");
    assert!(has_key(&mut w.rt, "bot:b1:secret-add-form"));
    type_into(&mut w, "bot:b1:secret-name", "vault_pass");
    type_into(
        &mut w,
        "bot:b1:secret-site",
        "https://vault.example.net/auth",
    );
    let made_up_secret = format!("secret-val-{}", 9941);
    type_into(&mut w, "bot:b1:secret-value", &made_up_secret);
    assert_eq!(w.rt.state().bot_settings.secret_value, made_up_secret);

    press(&mut w, "bot:b1:secret-save");
    idle(&mut w);
    // The secret value is wiped once the save succeeded and absent from `app.forms`.
    assert!(
        w.rt.state().bot_settings.secret_value.is_empty(),
        "secret_value buffer must be cleared after a successful save"
    );
    assert_eq!(w.rt.state().forms.typed("bot:b1:secret-value"), None);

    let put_reqs = requests_of(&w.service, "put_secret");
    assert_eq!(put_reqs.len(), 1);
    assert_eq!(
        fields_of(&put_reqs[0]),
        json!({
            "bot": "b1",
            "name": "vault_pass",
            "site": "vault.example.net",
            "value": made_up_secret,
        })
    );
    assert!(shows(&mut w.rt, "vault_pass"));
    assert!(shows(&mut w.rt, "vault.example.net"));
    assert!(
        !shows(&mut w.rt, &made_up_secret),
        "secret value must never be echoed in rendered UI"
    );
}

#[test]
fn routine_dry_run_notepad_and_output_schema_wire_exact_rpcs() {
    let service = Fixture::start(Data::sample());
    botpages_made_up::install(&service);
    service.answer_with("test_routine", |_, _| {
        json!({
            "wouldRun": true,
            "precheckOutput": "3 items ready",
            "renderedPrompt": "Summarise the 3 items.",
            "nextRunMs": picture_now() + 3_600_000,
        })
    });
    let notepad_entries = Arc::new(Mutex::new(vec![json!({
        "key": "last_seen_id",
        "value": "42",
        "updatedAt": picture_now() - 60_000,
    })]));
    let np_get = Arc::clone(&notepad_entries);
    service.answer_with(
        "get_routine_notepad",
        move |_, _| json!({"entries": *np_get.lock().expect("lock")}),
    );
    let np_set = Arc::clone(&notepad_entries);
    service.answer_with("set_routine_notepad", move |_, req| {
        let mut entries = np_set.lock().expect("lock");
        let k = req["key"].as_str().unwrap_or_default().to_owned();
        entries.retain(|e| e["key"] != k);
        if let Some(v) = req["value"].as_str() {
            entries.push(json!({"key": k, "value": v, "updatedAt": picture_now()}));
        }
        json!({"ok": true, "entries": *entries})
    });

    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        Some("b1"),
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, native::window::picture_ready);
    let mut w = World { rt, service };

    go_page(&mut w, 1); // Routines
    idle(&mut w);

    // 1. Dry-run ("Test run") -> calls test_routine and shows preview.
    press(&mut w, "routine-r1-more");
    press(&mut w, "routine-r1-menu:1");
    idle(&mut w);
    let test_reqs = requests_of(&w.service, "test_routine");
    assert_eq!(test_reqs.len(), 1);
    assert_eq!(
        fields_of(&test_reqs[0]),
        json!({"bot": "b1", "routineId": "r1"})
    );
    assert!(shows(&mut w.rt, "Would run"));
    assert!(shows(&mut w.rt, "3 items ready"));
    assert!(shows(&mut w.rt, "Summarise the 3 items."));
    press(&mut w, "routine-r1-dry-run-close");
    assert!(!has_key(&mut w.rt, "routine-r1-dry-run-panel"));

    // 2. Notepad disclosure -> get_routine_notepad & set_routine_notepad.
    press(&mut w, "routines:b1:notepad-open:r1/summary");
    idle(&mut w);
    let get_np = requests_of(&w.service, "get_routine_notepad");
    assert_eq!(get_np.len(), 1);
    assert_eq!(fields_of(&get_np[0]), json!({"bot": "b1", "routine": "r1"}));
    assert!(shows(&mut w.rt, "last_seen_id"));

    type_into(&mut w, "routines:b1:notepad:r1:key", "digest_date");
    type_into(&mut w, "routines:b1:notepad:r1:val", "2026-12-18");
    press(&mut w, "routine-r1-notepad-save");
    idle(&mut w);
    let set_np = requests_of(&w.service, "set_routine_notepad");
    assert_eq!(set_np.len(), 1);
    assert_eq!(
        fields_of(&set_np[0]),
        json!({"bot": "b1", "routine": "r1", "key": "digest_date", "value": "2026-12-18"})
    );
    assert!(shows(&mut w.rt, "digest_date"));
    assert!(shows(&mut w.rt, "2026-12-18"));

    // 3. Routine dialog with optional structured outputSchema.
    press(&mut w, "routines-new");
    press(&mut w, "routines:dialog:more/summary");
    type_into(&mut w, "routines:dialog:name", "Structured check");
    type_into(&mut w, "routines:dialog:prompt", "Check orchard moisture.");
    type_into(
        &mut w,
        "routines:dialog:output_schema",
        "{\"type\":\"object\",\"properties\":{\"ok\":{\"type\":\"boolean\"}}}",
    );
    press(&mut w, "routines-go");
    idle(&mut w);
    let set_r = requests_of(&w.service, "set_routine");
    assert_eq!(set_r.len(), 1);
    assert_eq!(
        set_r[0]["routine"]["outputSchema"],
        json!({"type": "object", "properties": {"ok": {"type": "boolean"}}})
    );
}

#[test]
fn memory_fts_search_queries_scoped_and_global_and_renders_ranked_snippets() {
    let service = Fixture::start(Data::sample());
    botpages_made_up::install(&service);
    service.answer_with("search_memory", |_, req| {
        let q = req["text"].as_str().unwrap_or_default();
        json!({
            "hits": [
                {
                    "bot": "b1",
                    "name": "firmware-layout.md",
                    "modifiedMs": picture_now() - 120_000,
                    "snippet": format!("Matched `{q}` in memory note.")
                }
            ]
        })
    });
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        Some("b1"),
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    settle(&mut rt, native::window::picture_ready);
    let mut w = World { rt, service };

    go_page(&mut w, 2); // Memory
    idle(&mut w);

    // Bot-scoped FTS search.
    type_into(&mut w, "memory:search:query", "bootloader");
    press(&mut w, "memory-search-go");
    idle(&mut w);
    let reqs = requests_of(&w.service, "search_memory");
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        fields_of(&reqs[0]),
        json!({"text": "bootloader", "bot": "b1", "limit": 50})
    );
    assert!(shows(&mut w.rt, "Matched `bootloader` in memory note."));
    assert!(has_key(&mut w.rt, "memory-search-open-0"));

    // Switch to global scope ("All memory") -> re-runs without `bot` or `projectId`.
    choose_select(&mut w, "memory:search:scope", "All memory");
    idle(&mut w);
    let reqs = requests_of(&w.service, "search_memory");
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        fields_of(&reqs[1]),
        json!({"text": "bootloader", "limit": 50})
    );
}

#[test]
fn connector_retry_and_briefs_history_wire_exact_rpcs() {
    let mut w = world();
    w.service.change(|data| {
        let list = data.addons.connectors.entry("b1".into()).or_default();
        if let Some(c) = list.iter_mut().find(|c| c["name"] == "docs") {
            c["error"] = json!("connection refused");
            c["health"] = json!("open");
            c["consecutiveFailures"] = json!(3);
        }
    });
    w.service.answer_with("list_briefs", |_, req| {
        if req["bot"] == "b1" {
            json!({
                "briefs": [
                    {
                        "id": "br-1",
                        "bot": "b1",
                        "conversation": "c1",
                        "title": "Morning orchard brief",
                        "summary": "Frost alert overnight; watering paused.",
                        "atMs": picture_now() - 300_000,
                        "actions": [
                            {
                                "id": "act-1",
                                "label": "Send frost alert",
                                "preview": "Notify team channel about frost.",
                                "tool": "mail",
                                "arguments": {},
                                "risk": "medium",
                                "status": "pending"
                            }
                        ]
                    }
                ]
            })
        } else {
            json!({"briefs": []})
        }
    });
    w.service.answer("act_brief", json!({}));

    // 1. Connector retry on failed/open connector.
    press(&mut w, "addons");
    idle(&mut w);
    press(&mut w, "addons:connectors:open:docs/summary");
    assert!(has_key(&mut w.rt, "connector-docs-b1-retry"));
    press(&mut w, "connector-docs-b1-retry");
    idle(&mut w);
    let retry_reqs = requests_of(&w.service, "retry_connector");
    assert_eq!(retry_reqs.len(), 1);
    assert_eq!(
        fields_of(&retry_reqs[0]),
        json!({"bot": "b1", "name": "docs"})
    );
    assert!(!has_key(&mut w.rt, "connector-docs-b1-retry"));

    // 2. Past briefs of Today -> list_briefs + act_brief.
    press(&mut w, "today");
    idle(&mut w);
    press(&mut w, "today-tab:1");
    idle(&mut w);
    let brief_reqs = requests_of(&w.service, "list_briefs");
    assert!(
        brief_reqs.iter().any(|r| r["bot"] == "b1"),
        "list_briefs must be requested for bots"
    );
    assert!(shows(&mut w.rt, "Morning orchard brief"));
    assert!(shows(&mut w.rt, "Send frost alert"));

    press(&mut w, "past-brief-br-1-act-1-approve");
    idle(&mut w);
    let act_reqs = requests_of(&w.service, "act_brief");
    assert_eq!(act_reqs.len(), 1);
    assert_eq!(
        fields_of(&act_reqs[0]),
        json!({
            "bot": "b1",
            "brief": "br-1",
            "action": "act-1",
            "decision": "approve",
            "revision": 1,
        })
    );
}

#[test]
fn plugins_and_recipes_panel_lists_previews_and_installs_bundles_and_recipes() {
    let mut w = world();
    let sha = "a".repeat(64);
    let installed = Arc::new(Mutex::new(vec![json!({
        "id": "weather-kit",
        "version": "1.0.0",
        "sha256": sha,
        "manifest": {
            "id": "weather-kit",
            "name": "Weather Kit",
            "version": "1.0.0",
            "description": "Reads local weather sensors.",
            "needs": {"hosts": ["weather.example.net"], "folders": [], "commands": [], "secrets": []}
        }
    })]));
    let p_list = Arc::clone(&installed);
    w.service.answer_with("list_plugins", move |_, _| {
        json!({"plugins": *p_list.lock().expect("lock"), "running": ["weather-kit"], "runningCount": 1})
    });
    let sha_prev = "b".repeat(64);
    let sha_prev_clone = sha_prev.clone();
    w.service.answer_with("preview_plugin", move |_, _| {
        json!({
            "manifest": {
                "id": "calendar-kit",
                "name": "Calendar Kit",
                "version": "0.2.0",
                "description": "Checks daily events.",
                "author": "Orchard Lab",
                "needs": {"hosts": ["cal.example.net"], "folders": [], "commands": [], "secrets": []}
            },
            "sha256": sha_prev_clone,
            "isUpdate": false,
            "addedHosts": ["cal.example.net"],
            "addedFolders": [],
            "addedCommands": [],
            "addedSecrets": []
        })
    });
    let p_inst = Arc::clone(&installed);
    w.service.answer_with("install_plugin", move |_, req| {
        let entry = json!({
            "id": "calendar-kit",
            "version": "0.2.0",
            "sha256": req["sha256"],
            "manifest": {
                "id": "calendar-kit",
                "name": "Calendar Kit",
                "version": "0.2.0",
                "description": "Checks daily events.",
                "needs": {"hosts": ["cal.example.net"], "folders": [], "commands": [], "secrets": []}
            }
        });
        p_inst.lock().expect("lock").push(entry.clone());
        json!({"plugin": entry})
    });
    w.service.answer(
        "list_recipes",
        json!({
            "recipes": [
                {
                    "id": "morning-brief",
                    "name": "Morning Brief",
                    "description": "Summarises weather and tasks at 08:00.",
                    "prompt": "Prepare the morning brief.",
                    "plugins": ["weather-kit"]
                }
            ]
        }),
    );
    w.service.answer(
        "install_recipe",
        json!({
            "recipe": {"id": "morning-brief", "name": "Morning Brief"},
            "routine": {"id": "r-new", "name": "Morning Brief"},
            "resolvedPlugins": [{"id": "weather-kit", "status": "attached"}]
        }),
    );

    press(&mut w, "addons");
    go_addons_page(&mut w, "Bundles & Recipes");
    idle(&mut w);

    assert!(shows(&mut w.rt, "Weather Kit"));
    assert!(shows(&mut w.rt, "Running"));
    assert!(shows(&mut w.rt, "Morning Brief"));
    assert!(shows(&mut w.rt, "Uses the weather-kit bundle"));

    // Preview local .mcpb plugin bundle.
    type_into(&mut w, "addons:plugins:path", "/tmp/calendar-kit.mcpb");
    press(&mut w, "addons-plugins-preview");
    idle(&mut w);
    let prev_reqs = requests_of(&w.service, "preview_plugin");
    assert_eq!(prev_reqs.len(), 1);
    assert_eq!(
        fields_of(&prev_reqs[0]),
        json!({"path": "/tmp/calendar-kit.mcpb"})
    );
    assert!(shows(&mut w.rt, "Calendar Kit v0.2.0"));
    assert!(shows(&mut w.rt, "cal.example.net"));

    // Confirm install (pinned to previewed SHA-256).
    press(&mut w, "addons-plugins-install");
    idle(&mut w);
    let inst_reqs = requests_of(&w.service, "install_plugin");
    assert_eq!(inst_reqs.len(), 1);
    assert_eq!(
        fields_of(&inst_reqs[0]),
        json!({"path": "/tmp/calendar-kit.mcpb", "sha256": sha_prev})
    );
    assert!(shows(&mut w.rt, "Calendar Kit"));
    assert!(shows(&mut w.rt, "Installed Calendar Kit."));

    // Install a recipe onto the default bot.
    press(&mut w, "addons-recipe-install-morning-brief");
    idle(&mut w);
    let rec_reqs = requests_of(&w.service, "install_recipe");
    assert_eq!(rec_reqs.len(), 1);
    assert_eq!(
        fields_of(&rec_reqs[0]),
        json!({"bot": "b1", "recipeId": "morning-brief"})
    );
    assert!(shows(&mut w.rt, "Installed Morning Brief."));
}

// ---- Today ----

/// The local midnight of the made-up day, and 18:00 of the day before it.
fn made_up_day() -> (i64, i64) {
    let midnight = native::times::Fixed(0).ms(2026, 11, 30, 0, 0);
    (midnight, midnight - 6 * 3_600_000)
}

fn brief_action(status: &str, revision: u32) -> Value {
    json!({"id": "a1", "label": "Send frost alert", "preview": "To: team@orchard\nBody: Frost tonight.",
        "tool": "probe__send_email", "arguments": {"body": "Frost tonight."},
        "editableFields": ["body"], "risk": "high", "status": status, "revision": revision})
}

fn brief_card(id: &str, at: i64, actions: Vec<Value>) -> Value {
    json!({"id": id, "bot": "b1", "conversation": "c-b1", "title": format!("Brief {id}"),
        "summary": "Frost alert overnight.", "atMs": at, "actions": actions})
}

fn run_row(routine: &str, name: &str, at: i64, outcome: &str, more: Value) -> Value {
    let mut run = json!({"atMs": at, "outcome": outcome});
    for (key, value) in more.as_object().expect("an object") {
        run[key] = value.clone();
    }
    json!({"bot": "b1", "routine": routine, "name": name, "run": run})
}

/// `world` whose service answers `list_today` with what is in the returned cell.
fn today_world(listed: Value) -> (World, Arc<Mutex<Value>>) {
    let mut w = world();
    press(&mut w, "addons");
    idle(&mut w);
    let cell = Arc::new(Mutex::new(listed));
    let given = Arc::clone(&cell);
    w.service.answer_with("list_today", move |_, _| {
        given.lock().expect("lock").clone()
    });
    press(&mut w, "today");
    idle(&mut w);
    (w, cell)
}

/// Waits until the window shows `words`: a frame the service sent is taken in when it comes.
fn until_shown(w: &mut World, words: &str) {
    let wanted = words.to_owned();
    for _ in 0..200 {
        if shows(&mut w.rt, &wanted) {
            return;
        }
        w.service.send(json!({"type": "bots_changed"}));
        idle(w);
    }
    panic!("`{words}` never shown: {:?}", texts(&mut w.rt));
}

#[test]
fn today_is_the_first_screen_when_bots_exist_and_asks_for_the_local_day() {
    let mut w = world();
    idle(&mut w);
    let asked = requests_of(&w.service, "list_today");
    let (midnight, evening) = made_up_day();
    assert_eq!(
        fields_of(asked.first().expect("Today asked for its list")),
        json!({"sinceMs": evening, "dayStartMs": midnight})
    );
    for key in ["today", "pause-all", "resume-all"] {
        assert!(has_key(&mut w.rt, key), "{key}");
    }
    assert!(shows(&mut w.rt, "No brief yet today"));
    // The made-up bots wait for one approval.
    assert!(
        has_key(&mut w.rt, "answer-q-bram-Approve"),
        "{:?}",
        texts(&mut w.rt)
    );
    assert!(shows(&mut w.rt, "No runs since 6 pm yesterday"));
    assert!(shows(&mut w.rt, "Nothing spent today."));
    press(&mut w, "addons");
    assert!(!shows(&mut w.rt, "Nothing spent today."));
    press(&mut w, "today");
    idle(&mut w);
    assert!(shows(&mut w.rt, "Nothing spent today."));
}

#[test]
fn today_tells_each_run_as_it_stands_and_runs_one_again_once() {
    let (midnight, evening) = made_up_day();
    let night = evening + 3_600_000;
    let (mut w, _) = today_world(json!({"briefs": [], "spend": [
        {"bot": "b1", "input": 12_300, "cached": 0, "output": 400, "cents": 12, "unpriced": 1}], "runs": [
        run_row("r1", "Morning", midnight + 8, "done", json!({"runId": "1"})),
        run_row("r2", "Watch", midnight + 7, "sent", json!({"runId": "2"})),
        run_row("r3", "Older", midnight + 6, "sent", json!({})),
        run_row("r4", "Quiet", midnight + 5, "silent", json!({"runId": "4"})),
        run_row("r5", "Mail", night, "failed", json!({"error": "the model server refused"})),
        run_row("r6", "Slept", night - 1, "missed", json!({"missedCount": 3})),
        run_row("r7", "Long", night - 2, "limit", json!({"error": "stopped after 3 tool rounds"})),
        run_row("r8", "Held", night - 3, "skipped", json!({"reason": "busy"})),
        run_row("r9", "Midnight", midnight, "done", json!({"runId": "9"})),
        run_row("r10", "Late", midnight - 1, "done", json!({"runId": "10"})),
    ]}));
    assert!(shows(&mut w.rt, "Maple") && shows(&mut w.rt, "≈ $0.12 or more"));
    // Newest first under the day each started in: each row says its own outcome and reason.
    let all = texts(&mut w.rt);
    let at = |words: &str| all.iter().position(|t| t == words).expect(words);
    let section = &all[at("Overnight and scheduled runs") + 1..at("Today's spend")];
    let told: Vec<&str> = (section.iter().map(String::as_str))
        // The avatar, the bot, the time and the button of each row.
        .filter(|t| !["M", "Maple", "Run again"].contains(t) && !t.contains(':'))
        .collect();
    #[rustfmt::skip]
    assert_eq!(told, [
        "Today",
        "Morning", "Done",
        "Watch", "Running",
        "Older", "Sent", "How it ended was not recorded.",
        "Quiet", "Nothing to report",
        "Midnight", "Done",
        "Overnight",
        "Late", "Done",
        "Mail", "Failed", "the model server refused",
        "Slept", "Missed", "3 slots were missed.",
        "Long", "Stopped", "stopped after 3 tool rounds",
        "Held", "Skipped", "The bot was busy.",
    ]);
    // One in flight cannot be run again.
    assert!(!has_key(&mut w.rt, "today-again-b1-r2"));
    w.service.refuse("run_routine", "busy", "the bot is busy");
    press(&mut w, "today-again-b1-r5");
    idle(&mut w);
    assert!(shows(&mut w.rt, "the bot is busy"));
    w.service.answer("run_routine", json!({"skipped": null}));
    w.rt.press_key("today-again-b1-r5");
    w.rt.press_key("today-again-b1-r5");
    idle(&mut w);
    let ran = requests_of(&w.service, "run_routine");
    assert_eq!(
        ran.len(),
        2,
        "the refused one, and one more for two presses"
    );
    assert_eq!(fields_of(&ran[1]), json!({"bot": "b1", "routineId": "r5"}));
}

#[test]
fn today_shows_every_pending_action_and_open_approval_and_decides_them_there() {
    let (midnight, _) = made_up_day();
    let mut briefs = vec![brief_card(
        "new",
        midnight + 1,
        vec![brief_action("pending", 1)],
    )];
    briefs.extend((0..120).map(|n| {
        brief_card(
            &format!("old{n}"),
            midnight - 90_000_000 - n,
            vec![brief_action("pending", 1)],
        )
    }));
    let (mut w, _) = today_world(json!({"briefs": briefs, "runs": [], "spend": []}));
    assert!(has_key(&mut w.rt, "today-brief-new-a1-approve"));
    assert!(has_key(&mut w.rt, "today-brief-old119-a1-approve"));
    assert!(shows(&mut w.rt, "High risk"));
    assert!(shows(&mut w.rt, "Body: Frost tonight."));

    w.service.answer("act_brief", json!({}));
    w.rt.press_key("today-brief-old119-a1-dismiss");
    w.rt.press_key("today-brief-old119-a1-dismiss");
    idle(&mut w);
    let acted = requests_of(&w.service, "act_brief");
    assert_eq!(acted.len(), 1, "two presses, one decision");
    assert_eq!(
        fields_of(&acted[0]),
        json!({"bot": "b1", "brief": "old119", "action": "a1", "decision": "dismiss", "revision": 1})
    );

    // An approval another bot's turn waits for, answered from here.
    w.service.change(|data| {
        data.more_attention.push(json!({"bot": "b2", "conversation": "c-b2", "title": "Pruning",
            "atMs": picture_now(), "busy": true, "line": "", "ended": null, "error": null,
            "questions": [{"question": "q9", "title": "Run a command?", "options": ["Approve", "Deny"],
                "kind": "run", "target": "pruner --now"}]}));
    });
    w.service.send(json!({"type": "question", "bot": "b2", "conversation": "c-b2", "question": "q9",
        "title": "Run a command?", "options": ["Approve", "Deny"], "kind": "run", "target": "pruner --now"}));
    until_shown(&mut w, "pruner --now");
    w.rt.press_key("answer-q9-Approve");
    idle(&mut w);
    let answered = requests_of(&w.service, "answer");
    assert_eq!(
        answered.iter().map(fields_of).collect::<Vec<_>>(),
        [json!({"bot": "b2", "conversation": "c-b2", "question": "q9", "choice": "Approve"})]
    );
}

#[test]
fn a_silent_day_says_that_it_ran_and_found_nothing() {
    let (midnight, _) = made_up_day();
    let (mut w, _) = today_world(json!({"briefs": [], "spend": [], "runs": [
        run_row("r1", "Morning", midnight + 8, "silent", json!({"runId": "1"}))]}));
    assert!(shows(&mut w.rt, "Morning ran and found nothing to report."));
}

#[test]
fn an_edit_that_meets_a_newer_revision_keeps_what_was_typed_and_is_approved_as_shown() {
    let (midnight, _) = made_up_day();
    let card = |action: Value| json!({"briefs": [brief_card("c", midnight + 1, vec![action])], "runs": [], "spend": []});
    let (mut w, listed) = today_world(card(brief_action("pending", 1)));
    w.service.refuse(
        "act_brief",
        "stale_revision",
        "the action changed since it was shown; read it again",
    );
    press(&mut w, "today-brief-c-a1-edit");
    // What runs is not what is typed until it is saved: no approval while editing.
    assert!(!has_key(&mut w.rt, "today-brief-c-a1-approve"));
    type_into(&mut w, "today-brief-c-a1-field-body", " Cover the pears.");
    press(&mut w, "today-brief-c-a1-save");
    idle(&mut w);
    assert!(shows(&mut w.rt, "the action changed since it was shown"));

    let mut newer = brief_action("pending", 2);
    newer["preview"] = json!("To: all@orchard\nBody: Frost tonight.");
    *listed.lock().expect("lock") = card(newer);
    w.service.answer("act_brief", json!({"dispatched": false}));
    w.service.send(json!({"type": "brief_changed", "bot": "b1", "card": brief_card("c", midnight + 1, vec![])}));
    until_shown(&mut w, "To: all@orchard");
    let field = node_of(&mut w.rt, "today-brief-c-a1-field-body").expect("the editor stays");
    assert_eq!(field["value"], "Frost tonight. Cover the pears.");
    press(&mut w, "today-brief-c-a1-save");
    idle(&mut w);
    let edits = requests_of(&w.service, "act_brief");
    assert_eq!(
        fields_of(edits.last().expect("sent")),
        json!({"bot": "b1", "brief": "c", "action": "a1", "decision": "edit", "revision": 2,
            "arguments": {"body": "Frost tonight. Cover the pears."}})
    );
    // Saved: the editor closes, and the approval names the revision shown.
    until_shown(&mut w, "To: all@orchard");
    press(&mut w, "today-brief-c-a1-approve");
    idle(&mut w);
    let sent = requests_of(&w.service, "act_brief");
    assert_eq!(sent.last().expect("sent")["decision"], "approve");
    assert_eq!(sent.last().expect("sent")["revision"], 2);
}

#[test]
fn a_brief_action_stands_the_same_in_chat_history_and_today_and_after_a_new_window() {
    let (midnight, _) = made_up_day();
    let entry = |action: Value| {
        let mut e = brief_card("c", midnight + 1, vec![action]);
        e["type"] = json!("brief_card");
        json!({"seq": 900, "at": midnight + 1, "entry": e})
    };
    let listed = Arc::new(Mutex::new(brief_action("pending", 1)));
    let serve = |service: &Fixture| {
        let given = Arc::clone(&listed);
        service.answer_with("list_today", move |_, _| {
            json!({"briefs": [brief_card("c", midnight + 1, vec![given.lock().expect("lock").clone()])],
                "runs": [], "spend": []})
        });
        let given = Arc::clone(&listed);
        service.answer_with("list_briefs", move |_, request| match request["bot"] == "b1" {
            true => json!({"briefs": [brief_card("c", midnight + 1, vec![given.lock().expect("lock").clone()])]}),
            false => json!({"briefs": []}),
        });
    };
    let mut w = world();
    w.service.change(move |data| {
        data.transcripts
            .get_mut("b1")
            .expect("b1 has one")
            .push(entry(brief_action("pending", 1)));
    });
    serve(&w.service);
    press(&mut w, "bot-b1");
    idle(&mut w);
    assert!(has_key(&mut w.rt, "brief-c-a1-approve"));

    *listed.lock().expect("lock") = brief_action("uncertain", 1);
    // As the service does: the card in the conversation is rewritten too.
    let stored = entry(brief_action("uncertain", 1));
    w.service.change(move |data| {
        let rows = data.transcripts.get_mut("b1").expect("b1 has one");
        *rows.last_mut().expect("the card") = stored;
    });
    w.service.send(json!({"type": "brief_changed", "bot": "b1",
        "card": brief_card("c", midnight + 1, vec![brief_action("uncertain", 1)])}));
    let words = "Outcome unknown: it may have happened";
    until_shown(&mut w, words);
    assert!(!has_key(&mut w.rt, "brief-c-a1-approve"));
    press(&mut w, "today");
    idle(&mut w);
    assert!(shows(&mut w.rt, words));
    assert!(!has_key(&mut w.rt, "today-brief-c-a1-approve"));
    press(&mut w, "today-tab:1");
    idle(&mut w);
    assert!(shows(&mut w.rt, words));
    assert!(!has_key(&mut w.rt, "past-brief-c-a1-approve"));

    // A new window on the same service: the same.
    let bridge = Bridge::start(w.service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let rt = runtime(app, (1180.0, 760.0), 1.0, false);
    let mut again = World {
        rt,
        service: w.service,
    };
    let listed_again = |w: &mut World| {
        settle(&mut w.rt, |a| {
            a.connected() && !a.state.bots.is_empty() && a.state.idle()
        });
        w.rt.finish_rows();
    };
    listed_again(&mut again);
    assert!(shows(&mut again.rt, words), "{:?}", texts(&mut again.rt));
    press(&mut again, "bot-b1");
    settle(&mut again.rt, |a| a.state.loaded && a.state.idle());
    again.rt.finish_rows();
    assert!(shows(&mut again.rt, words), "{:?}", texts(&mut again.rt));
    assert!(!has_key(&mut again.rt, "brief-c-a1-approve"));
    press(&mut again, "today");
    press(&mut again, "today-tab:1");
    listed_again(&mut again);
    assert!(shows(&mut again.rt, words), "{:?}", texts(&mut again.rt));
    assert!(!has_key(&mut again.rt, "past-brief-c-a1-approve"));
}

#[test]
fn pause_all_and_resume_all_say_what_they_did_from_the_window_and_the_status_item() {
    let mut w = world();
    w.service.answer(
        "set_paused",
        json!({"paused": ["b1"], "failed": [{"bot": "b2", "message": "it cannot be written"}]}),
    );
    set_bot_paused(&mut w, "b1", true);
    press(&mut w, "pause-all");
    idle(&mut w);
    until_shown(&mut w, "Paused 1 bot.");
    assert!(
        shows(&mut w.rt, "Could not pause Quill: it cannot be written"),
        "{:?}",
        texts(&mut w.rt)
    );
    w.service.answer(
        "set_paused",
        json!({"resumed": ["b1"], "kept": ["b2"], "failed": []}),
    );
    set_bot_paused(&mut w, "b1", false);
    set_bot_paused(&mut w, "b2", true);
    assert!(w.rt.press_tray_item(&["Resume All Bots"]));
    idle(&mut w);
    until_shown(&mut w, "Resumed 1 bot.");
    assert!(shows(&mut w.rt, "Quill stays paused: paused on its own."));
    let tray = w.rt.tray().expect("a status item").clone();
    let lines: Vec<String> = (tray.menu.entries.iter())
        .filter_map(|e| match e {
            weft_platform::Entry::Item(i) => Some(i.title.clone()),
            _ => None,
        })
        .collect();
    assert!(lines.contains(&"Resumed 1 bot.".to_owned()), "{lines:?}");
    assert!(
        lines.contains(&"Quill stays paused: paused on its own.".to_owned()),
        "{lines:?}"
    );
    assert!(w.rt.press_tray_item(&["Pause All Bots"]));
    idle(&mut w);
    let sent: Vec<Value> = requests_of(&w.service, "set_paused")
        .iter()
        .map(fields_of)
        .collect();
    assert_eq!(
        sent,
        [
            json!({"paused": true}),
            json!({"paused": false}),
            json!({"paused": true})
        ]
    );
}

fn set_bot_paused(w: &mut World, bot: &str, paused: bool) {
    let id = bot.to_owned();
    w.service.change(move |data| {
        let bot = data.bots.iter_mut().find(|b| b["id"] == id.as_str());
        bot.expect("a made-up bot")["paused"] = json!(paused);
    });
    w.service.send(json!({"type": "bots_changed"}));
}

/// Waits until the window no longer shows `words`.
fn until_gone(w: &mut World, words: &str) {
    for _ in 0..200 {
        if !shows(&mut w.rt, words) {
            return;
        }
        w.service.send(json!({"type": "bots_changed"}));
        idle(w);
    }
    panic!("`{words}` still shown: {:?}", texts(&mut w.rt));
}

#[test]
fn what_pause_all_and_resume_all_said_goes_once_it_is_no_longer_so() {
    let mut w = world();
    let paused = json!({"paused": ["b1"], "failed": [{"bot": "b2", "message": "no room"}]});
    w.service.answer("set_paused", paused.clone());
    set_bot_paused(&mut w, "b1", true);
    press(&mut w, "pause-all");
    idle(&mut w);
    until_shown(&mut w, "Paused 1 bot.");
    assert!(shows(&mut w.rt, "Could not pause Quill: no room"));
    // Resumed one by one, and the other paused from another window.
    set_bot_paused(&mut w, "b1", false);
    until_gone(&mut w, "Paused 1 bot.");
    set_bot_paused(&mut w, "b2", true);
    until_gone(&mut w, "Could not pause Quill");

    w.service.answer(
        "set_paused",
        json!({"resumed": ["b1"], "kept": ["b2"], "failed": []}),
    );
    press(&mut w, "resume-all");
    idle(&mut w);
    until_shown(&mut w, "Quill stays paused");
    set_bot_paused(&mut w, "b2", false);
    until_gone(&mut w, "Quill stays paused");
    assert!(shows(&mut w.rt, "Resumed 1 bot."));
    set_bot_paused(&mut w, "b1", true);
    until_gone(&mut w, "Resumed 1 bot.");

    // A press that fails leaves no older report beside its error.
    w.service.answer("set_paused", paused);
    press(&mut w, "pause-all");
    idle(&mut w);
    until_shown(&mut w, "Paused 1 bot.");
    w.service
        .refuse("set_paused", "internal", "the store is locked");
    press(&mut w, "pause-all");
    idle(&mut w);
    assert!(!shows(&mut w.rt, "Paused 1 bot."), "{:?}", texts(&mut w.rt));
}

/// The role of the element that shows exactly `words`.
fn role_of(w: &mut World, words: &str) -> Value {
    let tree = w.rt.tree();
    let node = find(&tree, &|n| n["text"] == words);
    node.unwrap_or_else(|| panic!("`{words}`: {:?}", texts(&mut w.rt)))["role"].clone()
}

#[test]
fn the_reason_of_a_silent_run_is_no_error_on_today_or_in_the_routine_row() {
    let (midnight, _) = made_up_day();
    let reason = "Nothing new since yesterday.";
    let (mut w, _) = today_world(json!({"briefs": [], "spend": [], "runs": [
        run_row("r1", "Morning", midnight + 8, "silent", json!({"runId": "1", "error": reason})),
        run_row("r2", "Mail", midnight + 7, "failed", json!({"error": "refused"}))]}));
    assert_ne!(role_of(&mut w, reason), "alert");
    assert_eq!(role_of(&mut w, "refused"), "alert");

    botpages_made_up::install(&w.service);
    w.service.answer(
        "list_routines",
        json!({"routines": [{"id": "r1", "name": "Morning", "prompt": "Look.", "enabled": true,
            "lastRun": {"atMs": midnight + 8, "outcome": "silent", "runId": "1", "error": reason}}]}),
    );
    press(&mut w, "bot-b1");
    idle(&mut w);
    go_page(&mut w, 1);
    idle(&mut w);
    assert_ne!(role_of(&mut w, reason), "alert");
}

#[test]
fn a_bot_opened_before_the_bots_are_listed_is_not_replaced_by_today() {
    let service = Fixture::start(Data::sample());
    let app = App::new(
        Bridge::start(service.socket().to_path_buf()),
        Zone::Fixed(0),
        Some(picture_now()),
        None,
    );
    let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
    // A notification is clicked before anything is taken in.
    rt.update(|app, _| app.open("b1"));
    settle(&mut rt, |a| {
        a.connected() && !a.state.bots.is_empty() && a.state.loaded && a.state.idle()
    });
    assert_eq!(rt.state().screen, Screen::Chat);
}

#[test]
fn what_waits_on_today_is_one_list_and_a_brief_leaves_it_once_it_is_decided() {
    let (midnight, _) = made_up_day();
    let (mut w, _) = today_world(json!({"runs": [], "spend": [], "briefs": [
        brief_card("new", midnight + 1, vec![brief_action("pending", 1)]),
        brief_card("done", midnight + 1, vec![brief_action("completed", 1)]),
        brief_card("old", midnight - 90_000_000, vec![brief_action("pending", 1)])]}));
    let list = by_key(&mut w.rt, "group-today-needs");
    let read = by_key(&mut w.rt, "group-today-brief");
    let of = |w: &mut World, key: &str| by_key(&mut w.rt, key);
    for waits in ["today-ask-c-b3", "today-brief-b1-new", "today-brief-b1-old"] {
        let at = of(&mut w, waits);
        assert!(
            at.y >= list.y && at.y + at.h <= list.y + list.h + 0.5,
            "{waits} is in the list"
        );
    }
    assert!(of(&mut w, "today-brief-b1-done").y > read.y);
    assert!(read.y > list.y + list.h);
}

#[test]
fn the_sidebar_counts_what_needs_you_lists_on_every_page() {
    let (midnight, _) = made_up_day();
    let (mut w, cell) = today_world(json!({"runs": [], "spend": [], "briefs": [
        brief_card("new", midnight + 1, vec![brief_action("pending", 1)]),
        brief_card("done", midnight + 1, vec![brief_action("completed", 1)])],
        "missed": [{"bot": "b1", "routine": "r7", "name": "Brief",
            "miss": {"firstDueMs": 1, "dueMs": 1, "count": 1, "why": "asleep"}}]}));
    let row = |w: &mut World| node_of(&mut w.rt, "today").expect("the row")["label"].clone();
    // The question of the made-up bot, the brief that is not decided and the run that was missed.
    assert_eq!(row(&mut w), "Today, 3 need you");
    let list = by_key(&mut w.rt, "group-today-needs");
    assert!(by_text_under(&mut w.rt, "group-today-needs", "3").y < list.y + 40.0);
    // On another page it goes on counting.
    press(&mut w, "addons");
    idle(&mut w);
    *cell.lock().expect("lock") = json!({"runs": [], "spend": [], "briefs": [], "missed": []});
    w.service
        .send(json!({"type": "routines_changed", "bot": "b1"}));
    settle(&mut w.rt, |a| native::today::waiting(a) == 1);
    native::window::rest(&mut w.rt);
    assert_eq!(row(&mut w), "Today, 1 needs you");
}

#[test]
fn a_list_the_page_cannot_read_is_not_counted_either() {
    let (midnight, _) = made_up_day();
    // The run that was missed says nothing of when it was due.
    let (mut w, _) = today_world(json!({"runs": [], "spend": [], "briefs": [
        brief_card("new", midnight + 1, vec![brief_action("pending", 1)])],
        "missed": [{"bot": "b1", "routine": "r7", "name": "Brief", "miss": {"why": "asleep"}}]}));
    let row = node_of(&mut w.rt, "today").expect("the row")["label"].clone();
    assert_eq!(row, "Today, 1 needs you");
    by_text_under(&mut w.rt, "group-today-needs", "1");
}

#[test]
fn what_the_bots_do_shows_though_the_days_list_failed() {
    let mut w = world();
    press(&mut w, "addons");
    idle(&mut w);
    w.service
        .refuse("list_today", "internal", "the disk is full");
    let whys = |w: &mut World| {
        let all = texts(&mut w.rt);
        all.iter()
            .filter(|t| t.contains("the disk is full"))
            .count()
    };
    // An earlier list stays, with why there is no newer one.
    press(&mut w, "today");
    idle(&mut w);
    assert!(shows(&mut w.rt, "Nothing spent today."));
    assert_eq!(whys(&mut w), 1, "{:?}", texts(&mut w.rt));
    assert!(has_key(&mut w.rt, "today-retry"));
    // With none at all, the bots are still there.
    press(&mut w, "addons");
    w.rt.update(|app, _| app.state.unwatch("day:"));
    press(&mut w, "today");
    idle(&mut w);
    assert!(shows(&mut w.rt, "the disk is full"));
    for words in ["Needs you", "Working", "Done since you last looked"] {
        assert!(shows(&mut w.rt, words), "{words}: {:?}", texts(&mut w.rt));
    }
    assert!(!shows(&mut w.rt, "Nothing spent today."));
}

#[test]
fn an_approval_on_today_is_inset_as_the_brief_cards_beside_it() {
    let (midnight, _) = made_up_day();
    let (mut w, _) = today_world(json!({"runs": [], "spend": [], "briefs": [
        brief_card("old", midnight - 90_000_000, vec![brief_action("pending", 1)])]}));
    let brief = by_key(&mut w.rt, "today-brief-b1-old");
    let asked = by_key(&mut w.rt, "today-ask-c-b3");
    let brief_title = by_text_under(&mut w.rt, "today-brief-b1-old", "Brief old");
    let asked_title = by_text_under(&mut w.rt, "today-ask-c-b3", "Run a command");
    close(asked_title.x - asked.x, brief_title.x - brief.x, "left");
    let below = |w: &mut World, of: Bounds, key: &str| {
        let last = by_key(&mut w.rt, key);
        of.y + of.h - (last.y + last.h)
    };
    let under_action = below(&mut w, brief, "today-brief-old-a1");
    let under_button = below(&mut w, asked, "answer-q-bram-Approve");
    close(under_button, under_action, "bottom");
    // A button in a corner is as far from one edge as from the other.
    let open = by_key(&mut w.rt, "open-c-b3");
    let allow = by_key(&mut w.rt, "answer-q-bram-Approve");
    let beside = asked.x + asked.w - open.x - open.w;
    close(open.y - asked.y, beside, "Open: over it as beside it");
    close(
        allow.x - asked.x,
        under_button,
        "the answer: under it as beside it",
    );
}

#[test]
fn a_new_local_day_asks_for_its_own_times() {
    let mut w = world();
    idle(&mut w);
    let mut second = World {
        rt: runtime(w.rt.state().sibling(), (1180.0, 760.0), 1.0, false),
        service: Fixture::start(Data::sample()),
    };
    settle(&mut second.rt, |a| {
        a.connected() && !a.state.bots.is_empty() && a.state.idle()
    });
    let (midnight, _) = made_up_day();
    let next = midnight + 86_400_000;
    for (window, rt) in [("first", &mut w.rt), ("new", &mut second.rt)] {
        let before = requests_of(&w.service, "list_today").len();
        // The day turns over and the service says nothing: the minute's tick notices.
        rt.update(|app, _| app.now += 86_400_000);
        rt.advance(61.0);
        settle(rt, |a| a.state.idle());
        let asked = requests_of(&w.service, "list_today");
        let asked: Vec<Value> = asked[before..].iter().map(fields_of).collect();
        assert_eq!(
            asked,
            [json!({"sinceMs": next - 21_600_000, "dayStartMs": next})],
            "the {window} window"
        );
    }
}

/// One proposed change of a note, as the service shows it.
fn note_change(id: &str, status: &str, revision: u64, more: Value) -> Value {
    let mut change = json!({"id": id, "bot": "b1", "path": "Projects/plan 2.md",
        "status": status, "reason": null, "revision": revision, "isNew": false,
        "newFolders": [], "notes": [], "diff": "@@ -1,2 +1,2 @@\n keep the pears\n-old line\n+new line\n",
        "atMs": picture_now(), "changedAtMs": picture_now(), "canApprove": true, "canUndo": false,
        "file": "/Users/made-up/Vault/Projects/plan 2.md"});
    for (key, value) in more.as_object().expect("an object") {
        change[key] = value.clone();
    }
    change
}

/// The window on Today, the service listing `changes` of a vault.
fn notes_today(changes: Vec<Value>) -> World {
    let mut w = world();
    press(&mut w, "addons");
    idle(&mut w);
    w.service.answer_with("list_proposals", move |_, _| {
        json!({"vault": {"vaultId": "v1", "path": "/Users/made-up/Vault", "bots": ["b1"],
            "blocked": null}, "proposals": changes.clone()})
    });
    press(&mut w, "today");
    idle(&mut w);
    w
}

fn last_of(w: &World, command: &str) -> Value {
    fields_of(requests_of(&w.service, command).last().expect("sent"))
}

#[test]
fn today_shows_the_whole_diff_of_a_note_change_and_approves_the_revision_shown() {
    let mut w = notes_today(vec![note_change("n1", "pending", 3, json!({}))]);
    for words in [
        "Needs you",
        "Projects/plan 2.md",
        "old line",
        "new line",
        "keep the pears",
    ] {
        assert!(shows(&mut w.rt, words), "{words}: {:?}", texts(&mut w.rt));
    }
    press(&mut w, "today-note-n1-approve");
    idle(&mut w);
    assert_eq!(
        last_of(&w, "act_note"),
        json!({"proposal": "n1", "decision": "approve", "revision": 3})
    );
    press(&mut w, "today-note-n1-dismiss");
    idle(&mut w);
    assert_eq!(last_of(&w, "act_note")["decision"], "dismiss");
}

#[test]
fn a_stale_note_change_says_why_and_an_applied_one_is_undone_or_opened() {
    let mut w = notes_today(vec![
        note_change(
            "n1",
            "stale",
            2,
            json!({"reason": "The note changed since this was shown.",
            "notes": ["The new text does not end with a new line."]}),
        ),
        note_change(
            "n2",
            "applied",
            1,
            json!({"canApprove": false, "canUndo": true}),
        ),
        note_change(
            "n3",
            "uncertain",
            1,
            json!({"canApprove": false,
            "reason": "Bate stopped while writing it."}),
        ),
    ]);
    for words in [
        "The note changed since this was shown.",
        "The new text does not end with a new line.",
        "Bate stopped while writing it.",
    ] {
        assert!(shows(&mut w.rt, words), "{words}: {:?}", texts(&mut w.rt));
    }
    for key in [
        "today-note-n2-approve",
        "today-note-n3-approve",
        "today-note-n3-undo",
    ] {
        assert!(!has_key(&mut w.rt, key), "{key}");
    }
    press(&mut w, "today-note-n1-approve");
    idle(&mut w);
    assert_eq!(last_of(&w, "act_note")["revision"], 2);
    press(&mut w, "today-note-n2-undo");
    idle(&mut w);
    assert_eq!(
        last_of(&w, "act_note"),
        json!({"proposal": "n2", "decision": "undo", "revision": 1})
    );
    press(&mut w, "today-note-n2-open");
    idle(&mut w);
    assert_eq!(
        w.rt.file_actions(),
        [(
            weft::FileAction::OpenFolder,
            "/Users/made-up/Vault/Projects/plan 2.md".into()
        )]
    );
}

/// The service sends an empty reason when there is nothing to say: no tile of Today makes an
/// alert of it.
#[test]
fn an_empty_reason_from_the_service_is_no_alert_on_today() {
    let empty_alert = |w: &mut World| {
        let tree = w.rt.tree();
        find(&tree, &|n| n["role"] == "alert" && n["text"] == "").is_some()
    };
    let mut w = notes_today(vec![note_change("n1", "pending", 1, json!({"reason": ""}))]);
    assert!(shows(&mut w.rt, "Projects/plan 2.md"));
    assert!(!empty_alert(&mut w), "a note change");

    let (midnight, _) = made_up_day();
    let (mut w, _) = today_world(json!({"briefs": [], "spend": [], "runs": [
        run_row("r1", "Mail", midnight + 8, "failed", json!({"error": ""}))]}));
    assert!(shows(&mut w.rt, "Mail"));
    assert!(!empty_alert(&mut w), "a run");
}

#[test]
fn a_note_change_of_unknown_outcome_is_dismissed_and_an_applied_one_says_what_ends() {
    let advice = "Before you dismiss it, open the note and see what it holds.";
    let ends = "From an off-the-record conversation: when that expires, Undo goes with it.";
    let mut w = notes_today(vec![
        note_change(
            "n1",
            "uncertain",
            4,
            json!({"canApprove": false, "notes": [advice]}),
        ),
        note_change(
            "n2",
            "applied",
            1,
            json!({"canApprove": false, "canUndo": true, "diff": "", "notes": [ends]}),
        ),
    ]);
    assert!(
        shows(&mut w.rt, advice) && shows(&mut w.rt, ends),
        "{:?}",
        texts(&mut w.rt)
    );
    assert!(has_key(&mut w.rt, "today-note-n1-open"));
    press(&mut w, "today-note-n1-dismiss");
    idle(&mut w);
    assert_eq!(
        last_of(&w, "act_note"),
        json!({"proposal": "n1", "decision": "dismiss", "revision": 4})
    );
}

/// The button asks for a folder under `tag`, which the person answers with `path`.
fn choose_vault_folder(w: &mut World, path: &str) {
    press(w, "settings-vault-choose");
    let panels = w.rt.pending_panels();
    assert_eq!(panels.len(), 1, "one panel is asked for");
    assert_eq!(panels[0].tag, "settings-vault");
    let weft::PanelOptions::Open(options) = &panels[0].options else {
        panic!("a folder is picked in an open panel");
    };
    assert!(options.directories && !options.multiple);
    assert!(w.rt.answer_panel(vec![path.into()]));
    idle(w);
}

#[test]
fn choosing_a_vault_shows_what_it_takes_away_and_who_reads_it_before_it_is_used() {
    let mut w = world();
    let loss = "While a vault is set no bot can run a shortcut, which can write any file.";
    w.service.answer(
        "check_vault",
        json!({"path": "/Users/made-up/Vault", "blockers": [], "losses": [loss],
            "warnings": ["A program you run yourself can still change it."], "accept": "abc"}),
    );
    press(&mut w, "settings");
    category(&mut w, "vault");
    idle(&mut w);
    choose_vault_folder(&mut w, "/Users/made-up/Vault");
    assert_eq!(
        last_of(&w, "check_vault"),
        json!({"path": "/Users/made-up/Vault"})
    );
    for words in [loss, "A program you run yourself can still change it."] {
        assert!(shows(&mut w.rt, words), "{words}: {:?}", texts(&mut w.rt));
    }
    assert!(requests_of(&w.service, "set_vault").is_empty());
    press(&mut w, "settings-vault-bot-b1");
    idle(&mut w);
    press(&mut w, "settings-vault-use");
    idle(&mut w);
    assert_eq!(
        last_of(&w, "set_vault"),
        json!({"path": "/Users/made-up/Vault", "bots": ["b1"], "accept": "abc"})
    );
}

#[test]
fn a_folder_that_cannot_be_a_vault_says_which_bot_and_setting_and_is_not_offered() {
    let mut w = world();
    let what = "Bram has the whole disk, so turn it off first.";
    w.service.answer(
        "check_vault",
        json!({"path": "/Users/made-up/Vault", "blockers": [{"bot": "b2", "what": what}],
            "losses": [], "warnings": [], "accept": "abc"}),
    );
    press(&mut w, "settings");
    category(&mut w, "vault");
    idle(&mut w);
    choose_vault_folder(&mut w, "/Users/made-up/Vault");
    assert!(shows(&mut w.rt, what), "{:?}", texts(&mut w.rt));
    assert!(!has_key(&mut w.rt, "settings-vault-use"));
}

#[test]
fn a_chosen_vault_is_shared_or_left_from_settings() {
    let mut w = world();
    w.service.answer(
        "get_vault",
        json!({"vault": {"vaultId": "v1", "path": "/Users/made-up/Vault", "bots": ["b1"],
            "blocked": "Bram has the whole disk, so turn it off first."}}),
    );
    press(&mut w, "settings");
    category(&mut w, "vault");
    idle(&mut w);
    for words in ["/Users/made-up/Vault", "Bram has the whole disk"] {
        assert!(shows(&mut w.rt, words), "{words}: {:?}", texts(&mut w.rt));
    }
    press(&mut w, "settings-vault-bot-b2");
    idle(&mut w);
    assert_eq!(last_of(&w, "set_vault_bots"), json!({"bots": ["b1", "b2"]}));
    press(&mut w, "settings-vault-leave");
    idle(&mut w);
    assert_eq!(last_of(&w, "set_vault"), json!({"path": null}));
}

// ---- Start Study ----

fn study_preview(more: Value) -> Value {
    let mut p = json!({"sourceName": "Maple", "cardId": "k1", "cardAtMs": picture_now(),
        "topic": "Frost protection", "topicHeld": null, "snippet": null, "snippetCut": false,
        "snippetHeld": null, "study": "s1",
        "needsStudyBot": false, "blockers": [], "folder": "Study", "started": null,
        "deeptutor": "DeepTutor is not set up for Study: it goes on without it.",
        "notes": ["It runs no command and controls no app."]});
    for (key, value) in more.as_object().expect("an object") {
        p[key] = value.clone();
    }
    p
}

/// Today with one Brief card of today, `preview_study` answered by what the cell holds.
fn study_today(preview: Value) -> (World, Arc<Mutex<Value>>) {
    let (midnight, _) = made_up_day();
    let (w, _) = today_world(json!({"runs": [], "spend": [],
        "briefs": [brief_card("k1", midnight + 1, vec![brief_action("pending", 1)])]}));
    let cell = Arc::new(Mutex::new(preview));
    let given = Arc::clone(&cell);
    w.service.answer_with("preview_study", move |_, _| {
        given.lock().expect("lock").clone()
    });
    (w, cell)
}

#[test]
fn start_study_shows_what_is_handed_over_and_starts_once_with_what_was_shown() {
    let (mut w, _) = study_today(study_preview(json!({})));
    w.service.answer_with(
        "start_study",
        |_, _| json!({"bot": "b1", "conversation": "c-b1", "started": true}),
    );
    assert!(
        has_key(&mut w.rt, "today-study-b1-k1"),
        "{:?}",
        texts(&mut w.rt)
    );
    assert!(requests_of(&w.service, "preview_study").is_empty());
    press(&mut w, "today-study-b1-k1");
    idle(&mut w);
    assert_eq!(
        last_of(&w, "preview_study"),
        json!({"bot": "b1", "brief": "k1"})
    );
    for words in [
        "From Maple, card k1",
        "not handed over",
        "Nothing is written until you approve it",
        "can still carry words from mail",
        "DeepTutor is not set up for Study",
        "runs no command",
    ] {
        assert!(shows(&mut w.rt, words), "{words}: {:?}", texts(&mut w.rt));
    }
    assert!(
        requests_of(&w.service, "start_study").is_empty(),
        "nothing yet"
    );
    press(&mut w, "today-study-start");
    // The button is off while the first press is on its way.
    assert!(!w.rt.press_key("today-study-start"));
    idle(&mut w);
    let asked = requests_of(&w.service, "start_study");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(
        fields_of(&asked[0]),
        json!({"bot": "b1", "brief": "k1", "topic": "Frost protection"})
    );
    // The study is opened.
    assert!(
        !shows(&mut w.rt, "Nothing spent today."),
        "{:?}",
        texts(&mut w.rt)
    );
}

#[test]
fn the_cards_summary_is_shown_whole_and_goes_only_when_it_is_switched_on() {
    let summary = "Frost is due on Friday night.\nCover the young pears.";
    for switched_on in [false, true] {
        let (mut w, _) = study_today(study_preview(json!({"snippet": summary})));
        w.service.answer_with(
            "start_study",
            |_, _| json!({"bot": "b1", "conversation": "c-b1", "started": true}),
        );
        press(&mut w, "today-study-b1-k1");
        idle(&mut w);
        // The study's panel shows the text whole before anything is switched.
        assert!(shows(&mut w.rt, summary), "{:?}", texts(&mut w.rt));
        if switched_on {
            press(&mut w, "study:b1:k1:snippet");
            idle(&mut w);
        }
        press(&mut w, "today-study-start");
        idle(&mut w);
        let mut sent = json!({"bot": "b1", "brief": "k1", "topic": "Frost protection"});
        if switched_on {
            sent["snippet"] = json!(summary);
        }
        assert_eq!(last_of(&w, "start_study"), sent);
    }
    let why = "The card's summary cannot be added: it shares words.";
    let (mut w, _) = study_today(study_preview(json!({"snippetHeld": why})));
    press(&mut w, "today-study-b1-k1");
    idle(&mut w);
    assert!(shows(&mut w.rt, why), "{:?}", texts(&mut w.rt));
    assert!(!w.rt.press_key("study:b1:k1:snippet"));
}

#[test]
fn start_study_waits_for_a_topic_and_for_every_setting_it_names() {
    let held = "The card's title is not filled in: it shares words. Type the topic.";
    let (mut w, preview) = study_today(study_preview(json!({"topic": null, "topicHeld": held,
        "study": null, "needsStudyBot": true, "blockers": ["There is no Study bot yet."]})));
    press(&mut w, "today-study-b1-k1");
    idle(&mut w);
    for words in [held, "There is no Study bot yet."] {
        assert!(shows(&mut w.rt, words), "{words}: {:?}", texts(&mut w.rt));
    }
    assert!(!w.rt.press_key("today-study-start"));
    idle(&mut w);
    assert!(requests_of(&w.service, "start_study").is_empty());

    *preview.lock().expect("lock") = study_preview(json!({"topic": null, "topicHeld": held}));
    w.service
        .answer_with("add_study_bot", |_, _| json!({"bot": "s1"}));
    press(&mut w, "today-study-add");
    idle(&mut w);
    assert_eq!(requests_of(&w.service, "add_study_bot").len(), 1);
    assert_eq!(requests_of(&w.service, "preview_study").len(), 2);
    assert!(!shows(&mut w.rt, "There is no Study bot yet."));
    assert!(!w.rt.press_key("today-study-start"));
    idle(&mut w);
    assert!(
        requests_of(&w.service, "start_study").is_empty(),
        "no topic yet"
    );
    type_into(&mut w, "study:b1:k1:topic", "Frost");
    type_into(&mut w, "study:b1:k1:focus", "Pears only");
    press(&mut w, "today-study-start");
    idle(&mut w);
    assert_eq!(
        last_of(&w, "start_study"),
        json!({"bot": "b1", "brief": "k1", "topic": "Frost", "focus": "Pears only"})
    );
}

#[test]
fn a_studied_brief_is_opened_and_one_of_an_installed_agent_says_why_it_cannot_be_studied() {
    let (mut w, _) = study_today(study_preview(
        json!({"started": {"bot": "b1", "conversation": "c-b1"}}),
    ));
    press(&mut w, "today-study-b1-k1");
    idle(&mut w);
    assert!(
        shows(&mut w.rt, "already started"),
        "{:?}",
        texts(&mut w.rt)
    );
    assert!(!has_key(&mut w.rt, "today-study-start"));
    press(&mut w, "today-study-open");
    idle(&mut w);
    assert!(!shows(&mut w.rt, "Nothing spent today."));

    let (mut w, _) = study_today(study_preview(json!({})));
    w.service.answer_with(
        "list_bots",
        |_, _| json!({"bots": [{"id": "b1", "name": "Maple", "agent": ["opencode"]}]}),
    );
    w.service.send(json!({"type": "bots_changed"}));
    until_shown(&mut w, "runs an installed agent");
    assert!(!has_key(&mut w.rt, "today-study-b1-k1"));
}

#[test]
fn a_line_of_a_note_change_that_wraps_is_shown_to_its_end() {
    // Just too long for one line beside the numbers: measured without its padding it would fit.
    let line = "a ".repeat(43);
    let mut w = notes_today(vec![note_change(
        "n1",
        "pending",
        1,
        json!({"diff": format!("@@ -0,0 +1,2 @@\n+short\n+{line}\n")}),
    )]);
    let short = by_key(&mut w.rt, "note-line-n1-1").h;
    assert_eq!(by_key(&mut w.rt, "note-line-n1-2").h, 2.0 * short);
}

#[test]
fn today_puts_what_waits_first_and_gives_an_empty_part_no_heading_of_its_own() {
    let (midnight, _) = made_up_day();
    let (mut w, listed) = today_world(json!({"runs": [], "spend": [], "briefs": [
        brief_card("new", midnight + 1, vec![brief_action("completed", 1)])]}));
    assert!(
        by_key(&mut w.rt, "group-today-needs").y < by_key(&mut w.rt, "group-today-brief").y,
        "what waits for the person comes before what there is to read"
    );
    for empty in ["group-today-runs", "group-today-spend"] {
        assert!(
            !has_key(&mut w.rt, empty),
            "{empty} has nothing: no heading"
        );
    }
    for says in ["No runs since 6 pm yesterday.", "Nothing spent today."] {
        assert!(shows(&mut w.rt, says), "{says} is still said");
    }
    *listed.lock().expect("lock") = json!({"runs": [], "spend": [], "briefs": []});
    press(&mut w, "addons");
    idle(&mut w);
    press(&mut w, "today");
    idle(&mut w);
    assert!(has_key(&mut w.rt, "today-quiet"));
    assert!(shows(&mut w.rt, "No brief yet today."));
}
