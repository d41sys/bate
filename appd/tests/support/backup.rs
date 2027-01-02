use super::*;

const PASSWORD: &str = "orchard in June";

fn start(home: &Path) -> Service {
    Service::start_with(home, |c| {
        c.env("APPD_ENGINE", home.join("fake-engine"))
            // Under the name it has in the app, which a backup leaves out.
            .env("APPD_KEYCHAIN", home.join("secrets.keychain"));
    })
}

fn names_of_bots(w: &mut Window) -> Vec<Value> {
    let bots = w.ok("list_bots", json!({}))["bots"].clone();
    (bots.as_array().unwrap().iter())
        .map(|bot| json!([bot["id"], bot["paused"]]))
        .collect()
}

#[test]
fn a_backup_brings_bots_chats_and_routines_to_another_mac_and_puts_what_was_there_aside() {
    let (one, two, out) = (home("backup-one"), home("backup-two"), home("backup-out"));
    let _one = start(&one);
    let mut w = Window::connect(&one);
    let bot = w.create_bot();
    say(&mut w, &bot, "n1", "hi");
    let routine = new_routine(&mut w, &bot, "Brief", daily_at_nine(), None);
    fs::write(one.join("bots").join(&bot).join("plums.md"), "Two rows.").unwrap();
    let db = rusqlite::Connection::open(one.join("app.db")).unwrap();
    db.execute(
        "INSERT INTO channels(bot, kind, token) VALUES (?1, 'telegram', 'CHANNEL-SECRET')",
        [&bot],
    )
    .unwrap();
    drop(db);
    let refused = w.err("make_backup", json!({"folder": &*out, "password": "short"}));
    assert_eq!(refused["code"], "bad_request", "{refused}");
    let inside = json!({"folder": one.join("bots"), "password": PASSWORD});
    assert_eq!(w.err("make_backup", inside)["code"], "bad_request");
    let made = w.ok(
        "make_backup",
        json!({"folder": &*out, "password": PASSWORD}),
    );
    assert_eq!(
        (&made["bots"], &made["conversations"], &made["leftOut"]),
        (&json!(1), &json!(1), &json!(0)),
        "{made}"
    );
    let file = made["path"].clone();
    let sealed = fs::read(file.as_str().unwrap()).unwrap();
    assert!(!sealed.windows(9).any(|w| w == b"Two rows."));

    let mut second = start(&two);
    let mut w = Window::connect(&two);
    let old = w.create_bot();
    let wrong = w.err(
        "check_backup",
        json!({"path": file, "password": "not the one"}),
    );
    assert_eq!(wrong["code"], "wrong_password", "{wrong}");
    let about = w.ok("check_backup", json!({"path": file, "password": PASSWORD}));
    let fields = json!({"path": file, "password": PASSWORD, "backup": about["id"]});
    let mut other = fields.clone();
    other["backup"] = json!("another");
    assert_eq!(w.err("restore_backup", other)["code"], "invalid_backup");
    // A turn is not cut off.
    w.ok("prompt", json!({"bot": old, "nonce": "n2", "text": "work"}));
    assert_eq!(w.err("restore_backup", fields.clone())["code"], "busy");
    w.ok("abort", json!({"bot": old}));
    w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "turn_end");
    assert_eq!(names_of_bots(&mut w), [json!([old, false])]);

    w.ok("restore_backup", fields);
    assert_eq!(second.0.wait().unwrap().code(), Some(75));
    drop(second);
    let mut second = start(&two);
    let mut w = Window::connect(&two);
    assert_eq!(names_of_bots(&mut w), [json!([bot, true])]);
    let opened = w.ok("open_bot", json!({"bot": bot}));
    assert!(opened["history"].to_string().contains("hi"), "{opened}");
    let routines = w.ok("list_routines", json!({"bot": bot}));
    assert_eq!(routines["routines"][0]["id"], routine.as_str());
    let plums = fs::read_to_string(two.join("bots").join(&bot).join("plums.md")).unwrap();
    assert_eq!(plums, "Two rows.");
    let db = fs::read(two.join("app.db")).unwrap();
    assert!(!db.windows(14).any(|w| w == b"CHANNEL-SECRET"));
    let told = w.ok("get_restored", json!({}));
    let aside = Path::new(told["aside"].as_str().unwrap());
    assert!(aside.join("bots").join(&old).is_dir(), "{told}");
    assert!(aside.join("app.db").is_file());

    // And back, with the two in each other's place.
    w.ok("undo_restore", json!({}));
    assert_eq!(second.0.wait().unwrap().code(), Some(75));
    drop(second);
    let _second = start(&two);
    let mut w = Window::connect(&two);
    assert_eq!(names_of_bots(&mut w), [json!([old, false])]);
    let told = w.ok("get_restored", json!({}));
    assert_eq!(told["wentBack"], true, "{told}");
    let aside = Path::new(told["aside"].as_str().unwrap());
    assert!(aside.join("bots").join(&bot).is_dir(), "{told}");
}
