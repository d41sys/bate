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

use native::app::{App, picture_now};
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
    press(&mut w, "routine-r1-dry-run");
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

    // 2. Briefs History tab in Activity -> list_briefs + act_brief.
    press(&mut w, "activity");
    idle(&mut w);
    press(&mut w, "activity-tab-briefs");
    idle(&mut w);
    let brief_reqs = requests_of(&w.service, "list_briefs");
    assert!(
        brief_reqs.iter().any(|r| r["bot"] == "b1"),
        "list_briefs must be requested for bots"
    );
    assert!(shows(&mut w.rt, "Morning orchard brief"));
    assert!(shows(&mut w.rt, "Send frost alert"));

    press(&mut w, "activity-brief-br-1-act-1-approve");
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
    assert!(shows(&mut w.rt, "weather-kit (installed)"));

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
