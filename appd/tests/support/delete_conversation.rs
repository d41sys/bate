//! `delete_conversation`: what was said is gone from the database and the bot's folder, what is
//! kept stays, and nothing of it runs.

use super::*;

/// Every trigram of it that begins with `zq` is in no other text of these tests.
const WORD: &str = "zquarbleflint";

/// Files under `dir` that hold `word`, as the disk has them.
fn holding(dir: &Path, word: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let kind = fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_dir() {
            found.extend(holding(&path, word));
        } else if kind.is_file()
            && (fs::read(&path).unwrap())
                .windows(word.len())
                .any(|w| w == word.as_bytes())
        {
            found.push(path);
        }
    }
    found
}

#[test]
fn a_deleted_conversation_leaves_none_of_its_words_and_what_it_used_still_counts() {
    let home = home("delete-words");
    let said = json!({"choices": [{"index": 0, "delta": {"content": format!("I keep {WORD}.")}}]});
    let (mut service, mut w, bot, _requests) = own_engine(&home, vec![said]);
    let peer = w.ok("create_bot", json!({"name": "Bee"}))["bot"]["id"].clone();
    let gone = conversations(&mut w, &bot)[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let text = format!("Remember {WORD}");
    w.ok("prompt", json!({"bot": bot, "nonce": "n1", "text": text}));
    turn_ended(&mut w);
    w.ok(
        "set_draft",
        json!({"bot": bot, "conversation": gone, "text": text}),
    );
    let other = w.ok("new_conversation", json!({"bot": bot}))["conversation"].clone();
    service.kill();

    // What takes more than a turn to make: each holds the word where the service keeps it.
    let bot_dir = home.join("bots").join(&bot);
    let sessions = bot_dir.join(".agentcore/sessions");
    assert!(!holding(&sessions, WORD).is_empty(), "the engine keeps it");
    fs::write(sessions.join("before1.jsonl"), WORD).unwrap();
    fs::create_dir_all(bot_dir.join("filmstrip")).unwrap();
    fs::write(bot_dir.join("filmstrip/f1.png"), WORD).unwrap();
    fs::create_dir_all(bot_dir.join("memory")).unwrap();
    let note = fs::canonicalize(&bot_dir).unwrap().join("memory/pears.md");
    let db = rusqlite::Connection::open(home.join("app.db")).unwrap();
    let used = |db: &rusqlite::Connection| -> (i64, i64) {
        let sum = "SELECT count(*), sum(input + output + unreported) FROM usage";
        db.query_row(sum, [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
    };
    let before = used(&db);
    assert!(before.0 > 0);
    let soon = 1000
        + std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
    for (sql, more) in [
        (
            "INSERT INTO later(bot, conversation, due_ms, note, chain) VALUES (?1, ?2, ?4, ?3, 0)",
            soon.to_string(),
        ),
        (
            "INSERT INTO delivery_outbox(bot, routine_id, kind, chat, text, dead_lettered, created_at, conversation) \
             VALUES (?1, '', 'telegram', ?4, ?3, 1, 1, ?2)",
            "7".into(),
        ),
        (
            "INSERT INTO earlier_sessions(conversation, session) SELECT ?2, ?4 WHERE ?1 != ?3",
            "before1".into(),
        ),
        (
            "INSERT INTO step_frames(id, bot, conversation, step_index, label, mime, bytes, sha256, filename, at) \
          VALUES ('f1', ?1, ?2, 0, ?3, 'image/png', 1, '', ?4, 1)",
            "f1.png".into(),
        ),
        (
            "INSERT INTO file_copies(id, bot, conversation, path, earlier, who, at) VALUES ('k1', ?1, ?2, ?4, ?3, 'bot', 1)",
            "/made/up.txt".into(),
        ),
        (
            "INSERT INTO mail(from_bot, to_bot, text, state, at, answer, from_conversation) \
          VALUES (?1, ?4, ?3, 'answered', 1, ?3, ?2)",
            peer.as_str().unwrap().into(),
        ),
    ] {
        db.execute(sql, [&bot, &gone, WORD, &more]).unwrap();
    }
    db.execute(
        "INSERT INTO file_copies(id, bot, conversation, path, earlier, who, at) \
         VALUES ('k2', ?1, ?2, ?3, 'an older note', 'bot', 1)",
        [&bot, &gone, note.to_str().unwrap()],
    )
    .unwrap();
    drop(db);

    let (url, requests) = scripted_model(vec![]);
    let _service = Service::start_with(&home, |c| {
        c.env_remove("APPD_ENGINE")
            .env("BATE_MODEL_BASE_URL", &url)
            .env("APPD_LAN_PORT", "0");
    });
    let mut w = Window::connect(&home);
    let left = w.ok(
        "delete_conversation",
        json!({"bot": bot, "conversation": gone}),
    );
    assert_eq!(left, json!({"current": other}));

    // `zq` too: the search index keeps a text as its trigrams.
    for part in [WORD, "zqu"] {
        assert_eq!(holding(&home, part), Vec::<PathBuf>::new(), "{part}");
    }
    let found = w.ok("search", json!({"text": WORD}));
    assert!(!found.to_string().contains(&gone), "{found}");
    let db = rusqlite::Connection::open(home.join("app.db")).unwrap();
    assert_eq!(used(&db), before, "what was used still counts");
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM later"), 0);
    assert_eq!(count("SELECT count(*) FROM delivery_outbox"), 0);
    assert_eq!(
        count("SELECT count(*) FROM file_copies"),
        1,
        "the note's history stays"
    );
    assert_eq!(w.ok("list_mail", json!({"bot": bot}))["mail"], json!([]));
    assert!(requests.try_recv().is_err(), "nothing of it ran");
}

#[test]
fn a_conversation_the_bot_works_in_is_not_deleted_and_the_last_one_is_replaced() {
    let home = home("delete-busy");
    let _service = Service::start(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let first = conversations(&mut w, &bot)[0]["id"].clone();
    w.ok("prompt", json!({"bot": bot, "nonce": "n1", "text": "ask"}));
    w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "question");
    let delete = |id: &Value| json!({"bot": bot, "conversation": id});
    assert_eq!(
        refusal(&mut w, "delete_conversation", delete(&first)),
        "busy"
    );
    assert_eq!(
        refusal(&mut w, "delete_conversation", json!({"bot": bot})),
        "bad_request"
    );

    // Another of its conversations can go meanwhile, and the turn goes on.
    let second = w.ok("new_conversation", json!({"bot": bot}))["conversation"].clone();
    w.ok("delete_conversation", delete(&second));
    assert_eq!(conversations(&mut w, &bot).len(), 1);
    assert_eq!(conversations(&mut w, &bot)[0]["busy"], true);
    w.ok("abort", json!({"bot": bot}));
    turn_ended(&mut w);
    w.ok("new_conversation", json!({"bot": bot, "ephemeral": true}));

    let now = w.ok("delete_conversation", delete(&first))["current"].clone();
    // One off the record does not take its place: what names no conversation never goes there.
    let left: Vec<Value> = (conversations(&mut w, &bot).into_iter())
        .filter(|c| c["ephemeral"] == false)
        .collect();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["id"], now);
    assert_ne!(now, first);
    let opened = w.ok("open_bot", json!({"bot": bot}));
    assert_eq!(opened["history"], json!([]));
    assert_eq!(
        refusal(&mut w, "delete_conversation", delete(&first)),
        "no_such_conversation"
    );
}

#[test]
fn a_chat_whose_conversation_was_deleted_goes_on_in_a_new_one_not_in_another_of_the_persons() {
    let home = home("delete-chat");
    let telegram = Telegram::start();
    let _service = Service::start_with(&home, |c| {
        c.env("APPD_ENGINE", home.join("fake-engine"))
            .env("BATE_TELEGRAM_API", &telegram.base);
    });
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let on = json!({"bot": bot, "kind": "telegram"});
    let mut token = on.clone();
    token["token"] = json!(Telegram::TOKEN);
    w.ok("set_channel", token);
    let code = w.ok("pair_channel", on)["code"]
        .as_str()
        .unwrap()
        .to_owned();
    telegram.say(7, &code);
    assert!(telegram.heard(7, 1).contains("Paired"));
    let own = conversations(&mut w, &bot)[0]["id"].clone();
    let chat = w.ok("new_conversation", json!({"bot": bot}))["conversation"].clone();
    telegram.say(7, "what is new");
    assert_eq!(telegram.heard(7, 2), "hello");
    turn_ended(&mut w);

    w.ok(
        "delete_conversation",
        json!({"bot": bot, "conversation": chat}),
    );
    telegram.say(7, "and now");
    assert_eq!(telegram.heard(7, 3), "hello");
    let of = |w: &mut Window, id: &Value| {
        w.ok("open_bot", json!({"bot": bot, "conversation": id}))["history"].to_string()
    };
    assert_eq!(of(&mut w, &own), "[]");
    let new = (conversations(&mut w, &bot).iter())
        .map(|c| c["id"].clone())
        .find(|id| *id != own)
        .unwrap();
    assert!(of(&mut w, &new).contains("and now"));
}

#[test]
fn a_delete_that_a_stop_cut_off_is_finished_at_the_next_start() {
    let home = home("delete-cut-off");
    let service = Service::start(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    drop((w, service));
    let sessions = home.join("bots").join(&bot).join(".agentcore/sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::write(sessions.join("s1.jsonl"), WORD).unwrap();
    let waiting = || -> i64 {
        let db = rusqlite::Connection::open(home.join("app.db")).unwrap();
        db.query_row("SELECT count(*) FROM deleting", [], |r| r.get(0))
            .unwrap()
    };
    rusqlite::Connection::open(home.join("app.db"))
        .unwrap()
        .execute(
            "INSERT INTO deleting(conversation, bot, sessions, frames) VALUES ('gone', ?1, '[\"s1\"]', '[]')",
            [&bot],
        )
        .unwrap();

    let _service = Service::start(&home);
    eventually("it is finished", || waiting() == 0);
    assert!(!sessions.join("s1.jsonl").exists());
}
