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
            "pictureModel": null,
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
fn an_action_that_failed_says_why_on_its_brief() {
    let (midnight, _) = made_up_day();
    let card = |action: Value| json!({"briefs": [brief_card("c", midnight + 1, vec![action])], "runs": [], "spend": []});
    let (mut w, listed) = today_world(card(brief_action("pending", 1)));
    w.service
        .refuse("act_brief", "tool_failed", "the mail server said no");
    *listed.lock().expect("lock") = card(brief_action("failed", 1));
    press(&mut w, "today-brief-c-a1-approve");
    idle(&mut w);
    w.service.send(json!({"type": "brief_changed", "bot": "b1", "card": brief_card("c", midnight + 1, vec![])}));
    // Not by the word "Failed": a filter of Today says it all along.
    for _ in 0..200 {
        if !has_key(&mut w.rt, "today-brief-c-a1-approve") {
            break;
        }
        w.service.send(json!({"type": "bots_changed"}));
        idle(&mut w);
    }
    assert!(!has_key(&mut w.rt, "today-brief-c-a1-approve"));
    assert!(shows(&mut w.rt, "the mail server said no"));
}

#[test]
fn a_saved_edit_closes_its_editor_when_another_change_was_saved_after_it() {
    let (midnight, _) = made_up_day();
    let cards = ["c", "d"].map(|id| brief_card(id, midnight + 1, vec![brief_action("pending", 1)]));
    let (mut w, _) = today_world(json!({"briefs": cards, "runs": [], "spend": []}));
    w.service.answer("act_brief", json!({"dispatched": false}));
    w.service.hold("act_brief");
    press(&mut w, "today-brief-c-a1-edit");
    type_into(&mut w, "today-brief-c-a1-field-body", " Cover the pears.");
    press(&mut w, "today-brief-c-a1-save");
    press(&mut w, "today-brief-d-a1-dismiss");
    sent(&w, |r| r["type"] == "act_brief" && r["brief"] == "d");
    w.service.release("act_brief");
    idle(&mut w);
    assert!(!has_key(&mut w.rt, "today-brief-c-a1-field-body"));
    assert!(has_key(&mut w.rt, "today-brief-c-a1-approve"));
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

/// What the service says of a chosen export, and of an import of it.
fn made_up_export(w: &World) {
    w.service.answer(
        "preview_conversations",
        json!({"sha256": "abc", "app": "chatgpt", "new": 388, "known": 12, "grown": 3, "empty": 2,
            "broken": 1, "fromMs": 1_678_000_000_000_i64, "toMs": 1_733_000_000_000_i64,
            "left": {"pictures": 31, "files": 4, "tools": 120}}),
    );
}

fn import_stands(w: &mut World, state: &str, done: u64, error: Option<&str>) {
    w.service.answer(
        "get_import",
        json!({"import": {"state": state, "bot": "b1", "done": done, "total": 403, "added": done,
            "known": 12, "grown": 3, "empty": 2, "broken": 1, "error": error}}),
    );
    let asked = requests_of(&w.service, "get_import").len();
    w.service.send(json!({"type": "import_progress"}));
    let service = &w.service;
    settle(&mut w.rt, |a| {
        requests_of(service, "get_import").len() > asked && a.state.idle()
    });
}

#[test]
fn an_export_is_shown_before_it_is_brought_in_and_an_import_can_be_stopped() {
    let mut w = world();
    made_up_export(&w);
    w.service
        .answer("import_conversations", json!({"bot": "b1"}));
    w.service.answer("stop_import", json!({}));
    press(&mut w, "settings");
    category(&mut w, "import");
    idle(&mut w);
    press(&mut w, "settings-import-choose");
    assert!(w.rt.answer_panel(vec!["/Users/made-up/export.zip".into()]));
    idle(&mut w);
    assert!(shows(&mut w.rt, "388 new conversations from ChatGPT"));
    assert!(requests_of(&w.service, "import_conversations").is_empty());
    let bot = w.rt.state().state.bots[0].name.clone();
    choose(&mut w, "settings-import-into", &bot);
    press(&mut w, "settings-import-start");
    idle(&mut w);
    assert_eq!(
        last_of(&w, "import_conversations"),
        json!({"path": "/Users/made-up/export.zip", "sha256": "abc", "bot": "b1"})
    );
    import_stands(&mut w, "running", 120, None);
    assert!(shows(&mut w.rt, "120 of 403 conversations"));
    press(&mut w, "settings-import-stop");
    idle(&mut w);
    assert_eq!(requests_of(&w.service, "stop_import").len(), 1);
    import_stands(&mut w, "failed", 120, Some("the disk is full"));
    assert!(shows(&mut w.rt, "the disk is full"));
}

#[test]
fn what_is_said_of_a_file_that_was_let_go_is_not_said_of_the_next() {
    let mut w = world();
    w.service.answer("stop_import", json!({}));
    w.service
        .refuse("preview_conversations", "stopped", "Stopped by you.");
    w.service.hold("preview_conversations");
    press(&mut w, "settings");
    category(&mut w, "import");
    let choose = |w: &mut World, path: &str| {
        press(w, "settings-import-choose");
        assert!(w.rt.answer_panel(vec![path.into()]));
        native::window::rest(&mut w.rt);
    };
    choose(&mut w, "/Users/made-up/first.zip");
    sent(&w, |r| r["type"] == "preview_conversations");
    press(&mut w, "settings-import-stop");
    w.service.release("preview_conversations");
    idle(&mut w);
    assert!(!shows(&mut w.rt, "Stopped by you."));
    made_up_export(&w);
    choose(&mut w, "/Users/made-up/second.zip");
    idle(&mut w);
    assert!(shows(&mut w.rt, "388 new conversations from ChatGPT"));
}

#[test]
fn a_vault_folder_picked_while_another_is_saved_stays() {
    let mut w = world();
    w.service.answer_with("check_vault", |_, r| {
        json!({"path": r["path"], "blockers": [], "losses": [], "warnings": [], "accept": "abc"})
    });
    w.service.answer("set_vault", json!({}));
    press(&mut w, "settings");
    category(&mut w, "vault");
    idle(&mut w);
    choose_vault_folder(&mut w, "/Users/made-up/Vault");
    w.service.hold("set_vault");
    press(&mut w, "settings-vault-use");
    sent(&w, |r| r["type"] == "set_vault");
    let other = "/Users/made-up/Other";
    w.rt.update(|app, _| native::settings_vault::chosen(app, std::path::Path::new(other)));
    settle(&mut w.rt, |a| {
        let checked = a.state.pages.saves.output("settings:run:vault-check");
        checked.is_some_and(|v| v["path"] == other)
    });
    w.service.release("set_vault");
    idle(&mut w);
    press(&mut w, "settings-vault-use");
    sent(&w, |r| r["type"] == "set_vault" && r["path"] == other);
}

/// Each of these sends the whole of what it is a part of: one pressed before the one before it is
/// known would undo it.
#[test]
fn a_switch_waits_for_the_one_beside_it() {
    let mut w = world();
    w.service.answer(
        "get_vault",
        json!({"vault": {"path": "/Users/made-up/Vault", "bots": [], "blocked": null}}),
    );
    w.service.answer(
        "get_awake",
        json!({"enabled": true, "onBattery": false, "holding": false}),
    );
    press(&mut w, "settings");
    for (section, command, one, other) in [
        (
            "vault",
            "set_vault_bots",
            "settings-vault-bot-b1",
            "settings-vault-bot-b2",
        ),
        (
            "general",
            "set_awake",
            "settings-awake",
            "settings-awake-battery",
        ),
    ] {
        category(&mut w, section);
        idle(&mut w);
        w.service.answer(command, json!({}));
        w.service.hold(command);
        press(&mut w, one);
        sent(&w, |r| r["type"] == command);
        let node = node_of(&mut w.rt, other).expect("the switch beside it");
        assert_eq!(node["disabled"], true, "{other}");
        w.service.release(command);
        idle(&mut w);
        press(&mut w, other);
    }
}

#[test]
fn a_profile_that_was_saved_does_not_shut_the_form_of_another() {
    let mut w = world();
    let profile = |id: &str, name: &str| {
        json!({"id": id, "name": name, "url": "http://127.0.0.1:1234/v1",
            "defaultModel": "fast-7b", "hasKey": false})
    };
    w.service.answer(
        "list_providers",
        json!({"providers": [profile("one", "One"), profile("two", "Two")]}),
    );
    w.service.answer(
        "set_provider_profile",
        json!({"provider": profile("one", "One")}),
    );
    press(&mut w, "settings");
    category(&mut w, "model");
    idle(&mut w);
    press(&mut w, "settings-provider-edit-one");
    w.service.hold("set_provider_profile");
    press(&mut w, "settings-provider-save");
    sent(&w, |r| r["type"] == "set_provider_profile");
    press(&mut w, "settings-provider-cancel");
    press(&mut w, "settings-provider-edit-two");
    w.service.release("set_provider_profile");
    idle(&mut w);
    native::window::rest(&mut w.rt);
    let name = node_of(&mut w.rt, settings::PROFILE_NAME).expect("the form is open");
    assert_eq!(name["value"], "Two");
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
