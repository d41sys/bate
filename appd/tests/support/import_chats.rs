//! Conversations brought in from the export of another app, through the service's socket, with
//! exports made up here and a model that answers by itself.

use super::*;
use std::io::Write as _;

/// A conversation as Claude gives it out, each message the person's and then the answer's.
fn claude(id: &str, name: &str, day: u32, said: &[&str]) -> Value {
    let at = |n: usize| format!("2024-03-{day:02}T10:{n:02}:00.000000Z");
    let messages: Vec<Value> = said
        .iter()
        .enumerate()
        .map(|(n, text)| {
            json!({"uuid": format!("{id}-{n}"), "sender": if n % 2 == 0 { "human" } else { "assistant" },
                "text": text, "created_at": at(n), "content": [{"type": "text", "text": text}],
                "attachments": [], "files": []})
        })
        .collect();
    json!({"uuid": id, "name": name, "created_at": at(0), "updated_at": at(said.len()),
        "account": {"uuid": "a"}, "chat_messages": messages})
}

/// A conversation as ChatGPT gives it out: a tree, each message under the one before.
fn chatgpt(id: &str, title: &str, said: &[&str]) -> Value {
    let mut mapping =
        json!({"root": {"id": "root", "message": null, "parent": null, "children": ["0"]}});
    for (n, text) in said.iter().enumerate() {
        let parent = n
            .checked_sub(1)
            .map_or("root".to_owned(), |n| n.to_string());
        mapping[n.to_string()] = json!({"id": n.to_string(), "parent": parent, "children": [],
            "message": {"author": {"role": if n % 2 == 0 { "user" } else { "assistant" }},
                "create_time": 1_700_000_000.25 + n as f64, "recipient": "all", "metadata": {},
                "content": {"content_type": "text", "parts": [text]}}});
    }
    json!({"id": id, "conversation_id": id, "title": title, "create_time": 1_700_000_000.25,
        "update_time": 1_700_000_100.5, "current_node": (said.len() - 1).to_string(), "mapping": mapping})
}

fn zipped(path: &Path, files: &[(&str, &str)]) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, text) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// Imports what `preview` was shown, and gives back how it ended.
fn import(w: &mut Window, path: &Path, preview: &Value, into: Value) -> Value {
    let mut fields = json!({"path": path, "sha256": preview["sha256"]});
    let Value::Object(into) = into else { panic!() };
    fields.as_object_mut().unwrap().extend(into);
    w.ok("import_conversations", fields);
    w.wait_for(|f| f["type"] == "import_progress" && f["state"] != "running");
    w.ok("get_import", json!({}))["import"].clone()
}

fn open(w: &mut Window, bot: &str, conversation: &Value) -> Vec<Value> {
    let asked = json!({"bot": bot, "conversation": conversation});
    let opened = w.ok("open_bot", asked);
    let rows = opened["history"].as_array().unwrap();
    rows.iter().map(|r| r["entry"].clone()).collect()
}

#[test]
fn an_export_is_looked_at_brought_in_once_found_and_gone_on_with() {
    build_engine();
    let home = home("import-conversations");
    let model = usage_model(true);
    let _service = start_with_usage_model(&home, &model);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let before = conversations(&mut w, &bot).len();

    // The second list has a conversation that is no conversation, and the first one again.
    let plums = claude(
        "c-plums",
        "Plum trees",
        4,
        &[
            "When do I prune the mirabelle?",
            "Prune the mirabelle in August.",
        ],
    );
    let first = json!([plums, claude("c-none", "Nothing", 5, &[])]).to_string();
    let second = format!(
        "[{},{},{}]",
        r#"{"uuid": "c-bad", "chat_messages": [7]}"#,
        plums,
        claude("c-hens", "", 6, &["How many hens?", "Four."])
    );
    let path = home.join("export.zip");
    let other = ("nested/shared_conversations.json", "not read");
    zipped(
        &path,
        &[
            ("conversations-001.json", &second),
            ("conversations-000.json", &first),
            other,
        ],
    );

    let preview = w.ok("preview_conversations", json!({"path": path}));
    assert_eq!(preview["app"], "claude");
    let counts = ["new", "known", "empty", "broken"].map(|k| preview[k].as_u64().unwrap());
    assert_eq!(counts, [2, 1, 1, 1], "{preview}");
    assert_eq!(
        conversations(&mut w, &bot).len(),
        before,
        "a look stores nothing"
    );

    // Not what the person was shown: nothing comes in.
    let wrong = json!({"path": path, "sha256": "0".repeat(64), "bot": bot});
    let refused = w.err("import_conversations", wrong);
    assert_eq!(refused["code"], "conversations_file_changed");

    let ended = import(&mut w, &path, &preview, json!({"bot": bot}));
    assert_eq!(ended["state"], "done", "{ended}");
    let counts = ["added", "known", "empty", "broken"].map(|k| ended[k].as_u64().unwrap());
    assert_eq!(counts, [2, 1, 1, 1], "{ended}");

    let hits = w.ok("search", json!({"text": "mirabelle"}))["hits"].clone();
    assert_eq!(hits.as_array().unwrap().len(), 2, "{hits}");
    let conversation = hits[0]["conversation"].clone();
    let listed = conversations(&mut w, &bot);
    let found = listed.iter().find(|c| c["id"] == conversation).unwrap();
    assert_eq!(
        (&found["title"], &found["archived"]),
        (&json!("Plum trees"), &json!(true))
    );
    assert_eq!(found["createdAt"], 1_709_546_400_000_u64);
    let entries = open(&mut w, &bot, &conversation);
    assert_eq!(entries[0]["text"], "When do I prune the mirabelle?");
    assert_eq!(entries[1]["delta"], "Prune the mirabelle in August.");

    // The same file again adds nothing.
    let preview = w.ok("preview_conversations", json!({"path": path}));
    assert_eq!((&preview["new"], &preview["known"]), (&json!(0), &json!(3)));
    let again = import(&mut w, &path, &preview, json!({"bot": bot}));
    assert_eq!(
        (&again["state"], &again["added"]),
        (&json!("done"), &json!(0))
    );
    assert_eq!(conversations(&mut w, &bot).len(), before + 2);

    // What names no conversation never goes to an imported one, also when no other is left.
    let own = conversations(&mut w, &bot)
        .iter()
        .find(|c| c["archived"] == false)
        .unwrap()["id"]
        .clone();
    let gone = json!({"bot": bot, "conversation": own});
    let current = w.ok("delete_conversation", gone)["current"].clone();
    let listed = conversations(&mut w, &bot);
    let fresh = listed.iter().find(|c| c["id"] == current).unwrap();
    assert_eq!(fresh["archived"], false, "{fresh}");

    // The bot gets what was said with the first prompt, which it has no model for yet, and no
    // second time.
    for (nonce, text) in [("n1", "And the quince?"), ("n2", "And the fig?")] {
        let prompt =
            json!({"bot": bot, "conversation": conversation, "nonce": nonce, "text": text});
        w.ok("prompt", prompt);
        turn_ended(&mut w);
        w.ok("set_model", json!({"bot": bot, "model": "m1"}));
    }
    assert_eq!(model.requests(), 1);
    let sent = model.bodies().last().unwrap()["messages"].to_string();
    assert_eq!(
        sent.matches("Prune the mirabelle in August.").count(),
        1,
        "{sent}"
    );
    assert!(sent.contains("And the quince?"), "{sent}");
    let entries = open(&mut w, &bot, &conversation);
    assert!(has_entry(&entries, "prompt", "text", "And the quince?"));
    // A fork from before that prompt has a new session, which is given it again.
    let fork = json!({"bot": bot, "conversation": conversation, "entry": "n1", "fork": true});
    let fork = w.ok("rewind", fork)["conversation"].clone();
    let prompt = json!({"bot": bot, "conversation": fork, "nonce": "n3", "text": "And the pear?"});
    w.ok("prompt", prompt);
    turn_ended(&mut w);
    let sent = model.bodies().last().unwrap()["messages"].to_string();
    assert_eq!(
        sent.matches("Prune the mirabelle in August.").count(),
        1,
        "{sent}"
    );
}

#[test]
fn a_search_keeps_to_its_choices_and_reads_on_from_where_it_stopped() {
    let home = home("search-choices");
    let _service = brief_service(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let path = home.join("conversations.json");
    let said = [
        "A plum?",
        "Yes, a plum.",
        "And a plum pie?",
        "Plum pie too.",
    ];
    let export = json!([claude("c-plums", "Plums", 4, &said)]);
    fs::write(&path, export.to_string()).unwrap();
    let preview = w.ok("preview_conversations", json!({"path": path}));
    import(&mut w, &path, &preview, json!({"bot": bot}));

    let mut at = Vec::new();
    let mut asked = json!({"text": "plum", "limit": 3});
    loop {
        let page = w.ok("search", asked.clone());
        for hit in page["hits"].as_array().unwrap() {
            assert_eq!(
                (&hit["archived"], &hit["title"]),
                (&json!(true), &json!("Plums"))
            );
            at.push(hit["atMs"].as_u64().unwrap());
        }
        let Some(next) = page.get("next") else { break };
        asked["next"] = next.clone();
    }
    assert_eq!(at.len(), 4);
    assert!(at.is_sorted_by(|a, b| a > b), "{at:?}");

    let count = |w: &mut Window, choice: Value| {
        let mut asked = json!({"text": "plum"});
        (asked.as_object_mut().unwrap()).extend(choice.as_object().unwrap().clone());
        w.ok("search", asked)["hits"].as_array().unwrap().len()
    };
    assert_eq!(count(&mut w, json!({"since": at[1]})), 2);
    assert_eq!(count(&mut w, json!({"until": at[1]})), 2);
    assert_eq!(count(&mut w, json!({"kind": "user"})), 2);
    assert_eq!(count(&mut w, json!({"archived": false})), 0);
    for (wrong, code) in [
        (json!({"since": "today"}), "bad_request"),
        (json!({"kind": "me"}), "bad_request"),
        (json!({"archived": "no"}), "bad_request"),
        (json!({"next": "4"}), "bad_request"),
        (json!({"projectId": "none"}), "no_such_project"),
    ] {
        let mut asked = json!({"text": "plum"});
        (asked.as_object_mut().unwrap()).extend(wrong.as_object().unwrap().clone());
        assert_eq!(w.err("search", asked)["code"], code, "{wrong}");
    }
}

/// Nothing was under way in what came in, nor in a fork of it, so the next start ends no turn
/// there; one the bot then began is ended, and goes on without the import a second time.
#[test]
fn a_restart_ends_only_a_turn_that_began_after_the_import() {
    let home = home("import-restart");
    let mut service = brief_service(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let path = home.join("conversations.json");
    let said = [
        "When do I prune the mirabelle?",
        "In August.",
        "And the fig?",
    ];
    let export = json!([
        claude("c-answered", "Plums", 4, &said[..2]),
        claude("c-asked", "Figs", 5, &said)
    ]);
    fs::write(&path, export.to_string()).unwrap();
    let preview = w.ok("preview_conversations", json!({"path": path}));
    let ended = import(&mut w, &path, &preview, json!({"bot": bot}));
    assert_eq!(ended["added"], 2, "{ended}");
    let hits = w.ok("search", json!({"text": "mirabelle"}))["hits"].clone();
    let came: Vec<Value> = (hits.as_array().unwrap().iter())
        .map(|hit| hit["conversation"].clone())
        .collect();
    assert_eq!(came.len(), 2, "{hits}");
    let ends = |w: &mut Window, conversation: &Value| -> Vec<Value> {
        let entries = open(w, &bot, conversation);
        (entries.into_iter())
            .filter(|e| e["type"] == "turn_end")
            .collect()
    };

    let restart = |service: &mut Service, w: Window| {
        drop(w);
        service.kill();
        *service = brief_service(&home);
        Window::connect(&home)
    };
    w = restart(&mut service, w);
    assert_eq!(attention(&mut w), Vec::<Value>::new());
    for conversation in &came {
        assert_eq!(ends(&mut w, conversation), Vec::<Value>::new());
    }

    // The bot had begun to answer when the service died.
    let ask = |w: &mut Window, nonce: &str, text: &str| {
        let prompt = json!({"bot": bot, "conversation": came[0], "nonce": nonce, "text": text});
        w.ok("prompt", prompt);
    };
    ask(&mut w, "n1", "work");
    w.wait_for(|f| f["type"] == "transcript" && f["entry"]["delta"] == "working");
    w = restart(&mut service, w);
    let closed = ends(&mut w, &came[0]);
    assert_eq!(closed.len(), 1, "{closed:?}");
    assert_eq!(closed[0]["interrupted"], json!({"mode": "act"}));
    assert_eq!(ends(&mut w, &came[1]), Vec::<Value>::new());
    ask(&mut w, "n2", "nothing");
    turn_ended(&mut w);
    let log = home.join("bots").join(&bot).join("prompts.log");
    let sent = complete_lines(&log);
    let told = sent.iter().filter(|line| line.contains("In August."));
    assert_eq!((sent.len(), told.count()), (2, 1), "{sent:?}");

    let fork = json!({"bot": bot, "conversation": came[0], "entry": "n1", "fork": true});
    let fork = w.ok("rewind", fork)["conversation"].clone();
    w = restart(&mut service, w);
    assert_eq!(ends(&mut w, &fork), Vec::<Value>::new());
}

#[test]
fn a_bare_file_comes_in_as_a_new_bots_and_what_it_says_is_kept_without_the_bots_secrets() {
    let home = home("import-new-bot");
    let _service = Service::start(&home);
    let mut w = Window::connect(&home);
    let path = home.join("conversations.json");
    // The file ends in the middle of its last conversation.
    let whole = json!([chatgpt(
        "g1",
        "Bees",
        &["Where do bees sleep?", "In the hive."]
    )])
    .to_string();
    let cut = format!(
        "{},{}",
        whole.trim_end_matches(']'),
        r#"{"id": "g2", "mapp"#
    );
    fs::write(&path, cut).unwrap();
    let preview = w.ok("preview_conversations", json!({"path": path}));
    assert_eq!(
        (&preview["app"], &preview["broken"]),
        (&json!("chatgpt"), &json!(1))
    );
    let ended = import(&mut w, &path, &preview, json!({"newBot": "From ChatGPT"}));
    assert_eq!(
        (&ended["added"], &ended["broken"]),
        (&json!(1), &json!(1)),
        "{ended}"
    );
    let hits = w.ok("search", json!({"text": "hive"}))["hits"].clone();
    assert_eq!(hits[0]["bot"], ended["bot"]);

    let secret = &made_up("import");
    let bot = w.create_bot();
    let ask = json!({"bot": bot, "nonce": "ask", "text": "secret hive hive.example.com"});
    w.ok("prompt", ask);
    let card = w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "question");
    let answer = json!({"bot": bot, "question": card["entry"]["question"], "value": secret});
    w.ok("answer_secret", answer);
    let told = format!("my key is {secret}");
    fs::write(
        &path,
        json!([chatgpt("g3", secret, &[&told, "Keep it safe."])]).to_string(),
    )
    .unwrap();
    let preview = w.ok("preview_conversations", json!({"path": path}));
    let ended = import(&mut w, &path, &preview, json!({"bot": bot}));
    assert_eq!(ended["added"], 1, "{ended}");
    assert!(!db_holds(&home, secret));
}

#[test]
fn a_stopped_import_leaves_whole_conversations_and_the_service_answers_meanwhile() {
    let home = home("import-stopped");
    let _service = Service::start(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let before = conversations(&mut w, &bot).len();
    let all: Vec<Value> = (0..20_000)
        .map(|n| {
            claude(
                &format!("c{n}"),
                "Many",
                4,
                &["one", "two", "three", "four"],
            )
        })
        .collect();
    let path = home.join("conversations.json");
    fs::write(&path, Value::from(all).to_string()).unwrap();
    let preview = w.ok("preview_conversations", json!({"path": path}));
    let fields = json!({"path": path, "sha256": preview["sha256"], "bot": bot});
    w.ok("import_conversations", fields.clone());
    w.wait_for(|f| f["type"] == "import_progress" && f["done"].as_u64() > Some(0));
    assert_eq!(w.err("import_conversations", fields)["code"], "busy");
    w.ok("stop_import", json!({}));
    w.wait_for(|f| f["type"] == "import_progress" && f["state"] != "running");
    let ended = w.ok("get_import", json!({}))["import"].clone();
    assert_eq!(ended["state"], "stopped", "{ended}");

    let listed = conversations(&mut w, &bot);
    let added = ended["added"].as_u64().unwrap() as usize;
    assert!(added > 0);
    assert_eq!(listed.len(), before + added);
    let db = rusqlite::Connection::open(home.join("app.db")).unwrap();
    let parts: i64 = db
        .query_row(
            "SELECT count(*) FROM imported i WHERE 4 != (SELECT count(*) FROM transcript t WHERE t.conversation = i.conversation)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(parts, 0, "every conversation has all its messages");
}
