//! Files a bot sends to a chat: Bate's own engine with a scripted model, and the chat apps'
//! stand-ins behind a door that takes what is uploaded.

use super::*;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nmade up";
const PDF: &[u8] = b"%PDF-1.4 made up";

/// Its path and its body.
type Upload = (String, Vec<u8>);

/// Stands before a chat app's stand-in: it takes the uploads, and hands on everything else.
struct Door {
    base: String,
    /// Each upload that came whole.
    taken: Arc<Mutex<Vec<Upload>>>,
    /// The connections it still cuts, each in the middle of an upload.
    cut: Arc<AtomicUsize>,
}

fn has(body: &[u8], part: &[u8]) -> bool {
    body.windows(part.len()).any(|w| w == part)
}

impl Door {
    fn before(inner: &str) -> Door {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let door = Door {
            base: base.clone(),
            taken: Arc::default(),
            cut: Arc::default(),
        };
        let (taken, cut) = (door.taken.clone(), door.cut.clone());
        let inner = inner.strip_prefix("http://").unwrap().to_owned();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (taken, cut) = (taken.clone(), cut.clone());
                let (inner, base) = (inner.clone(), base.clone());
                std::thread::spawn(move || {
                    let _ = pass(stream, &inner, &base, &taken, &cut);
                });
            }
        });
        door
    }

    fn uploads(&self, count: usize) -> Vec<Upload> {
        eventually("an upload", || self.taken.lock().unwrap().len() >= count);
        let all = self.taken.lock().unwrap().clone();
        assert_eq!(all.len(), count, "{:?}", all.iter().map(|u| &u.0));
        all
    }
}

fn pass(
    mut stream: TcpStream,
    inner: &str,
    base: &str,
    taken: &Mutex<Vec<Upload>>,
    cut: &AtomicUsize,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let (mut head, mut length) = (String::new(), 0usize);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap();
        }
        head.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    let path = head.split(' ').nth(1).unwrap_or("").to_owned();
    let upload = path.ends_with("/sendPhoto")
        || path.ends_with("/sendDocument")
        || path.starts_with("/upload")
        || head.contains("multipart/form-data");
    if upload
        && cut
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
    {
        reader.read_exact(&mut vec![0; length / 2])?;
        return Ok(());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let answer = if upload {
        taken.lock().unwrap().push((path.clone(), body));
        // Slack's file server answers with a word.
        match path.starts_with("/upload") {
            true => format!("OK - {length}"),
            false => json!({"ok": true, "id": "1", "result": {}}).to_string(),
        }
    } else if path == "/files.getUploadURLExternal" {
        json!({"ok": true, "upload_url": format!("{base}/upload?t=1"), "file_id": "F1"}).to_string()
    } else if path == "/files.completeUploadExternal" {
        taken.lock().unwrap().push((path, body));
        json!({"ok": true}).to_string()
    } else {
        let mut onward = TcpStream::connect(inner)?;
        onward.write_all(head.as_bytes())?;
        onward.write_all(&body)?;
        std::io::copy(&mut onward, &mut stream)?;
        return Ok(());
    };
    write!(
        stream,
        "HTTP/1.1 200 -\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
        answer.len()
    )
}

/// One answer of the model that sends each of `paths`.
fn sends(paths: &[&str]) -> Value {
    let calls: Vec<Value> = (paths.iter().enumerate())
        .map(|(n, path)| {
            json!({"index": n, "id": format!("c{n}"), "type": "function", "function":
                {"name": "send_file", "arguments": json!({"path": path}).to_string()}})
        })
        .collect();
    json!({"choices": [{"index": 0, "delta": {"tool_calls": calls}}]})
}

fn says(text: &str) -> Value {
    json!({"choices": [{"index": 0, "delta": {"content": text}}]})
}

/// A service whose own engine has a model of `script`, with the chat app `variable` names at
/// `base`, and a bot of it that holds a picture and a document.
fn sending(
    home: &Home,
    script: Vec<Value>,
    variable: &str,
    base: &str,
) -> (Service, Window, String, std::sync::mpsc::Receiver<Value>) {
    build_engine();
    let (url, requests) = scripted_model(script);
    let service = Service::start_with(home, |c| {
        c.env_remove("APPD_ENGINE")
            .env_remove("BATE_MODEL_API_KEY")
            .env("BATE_MODEL_BASE_URL", &url)
            .env("BATE_OUTBOX_RETRY_MS", "50")
            .env(variable, base);
    });
    let mut w = Window::connect(home);
    let bot = w.create_bot();
    w.ok("set_model", json!({"bot": bot, "model": "m1"}));
    fs::write(bot_dir(home, &bot).join("plot.png"), PNG).unwrap();
    fs::write(bot_dir(home, &bot).join("report.pdf"), PDF).unwrap();
    (service, w, bot, requests)
}

fn pair(w: &mut Window, bot: &str, kind: &str, tokens: Value, say: impl Fn(&str)) {
    let mut set = json!({"bot": bot, "kind": kind});
    for (key, value) in tokens.as_object().unwrap() {
        set[key] = value.clone();
    }
    w.ok("set_channel", set);
    eventually("the channel connected", || {
        let channels = w.ok("get_channels", json!({"bot": bot}));
        channel(&channels, kind)["connected"] == true
    });
    let code = w.ok("pair_channel", json!({"bot": bot, "kind": kind}))["code"].clone();
    say(code.as_str().unwrap());
    eventually("the chat paired", || {
        let channels = w.ok("get_channels", json!({"bot": bot}));
        channel(&channels, kind)["chats"]
            .as_array()
            .is_some_and(|c| !c.is_empty())
    });
}

/// What the model heard of its calls: the results in the request `after` them.
fn results(requests: &std::sync::mpsc::Receiver<Value>) -> Vec<String> {
    requests.recv_timeout(TIMEOUT).unwrap();
    let after = requests.recv_timeout(TIMEOUT).unwrap();
    (after["messages"].as_array().unwrap().iter())
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap().to_owned())
        .collect()
}

fn outbox(w: &mut Window, bot: &str) -> Vec<Value> {
    w.ok("list_outbox", json!({"bot": bot}))["entries"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn a_picture_and_a_pdf_reach_each_chat_once_though_a_connection_breaks_halfway() {
    let script = || vec![sends(&["plot.png", "report.pdf"]), says("Done.")];

    let (at, telegram) = (home("files-telegram"), Telegram::start());
    let door = Door::before(&telegram.base);
    let (_service, mut w, bot, requests) = sending(&at, script(), "BATE_TELEGRAM_API", &door.base);
    let token = json!({"token": Telegram::TOKEN});
    pair(&mut w, &bot, "telegram", token, |code| {
        telegram.say(7, code)
    });
    door.cut.store(1, Ordering::SeqCst);
    telegram.say(7, "send me both");
    // The person asked in their own chat, so nobody is asked again.
    for said in results(&requests) {
        assert!(said.contains("on its way"), "{said}");
    }
    let mut uploads = door.uploads(2);
    uploads.sort();
    assert!(uploads[0].0.ends_with("/sendDocument") && has(&uploads[0].1, PDF));
    assert!(has(&uploads[0].1, b"filename=\"report.pdf\""));
    assert!(uploads[1].0.ends_with("/sendPhoto") && has(&uploads[1].1, PNG));
    assert!(has(&uploads[1].1, b"name=\"chat_id\"\r\n\r\n7\r\n"));
    eventually("an empty outbox", || outbox(&mut w, &bot).is_empty());
    door.uploads(2);
    assert_eq!(telegram.heard(7, 2), "Done.");

    let (at, discord) = (home("files-discord"), Discord::start());
    let door = Door::before(&discord.base);
    let (_service, mut w, bot, _requests) = sending(&at, script(), "BATE_DISCORD_API", &door.base);
    let token = json!({"token": Discord::TOKEN});
    pair(&mut w, &bot, "discord", token, |code| {
        discord.say("55", code, json!({}))
    });
    door.cut.store(1, Ordering::SeqCst);
    discord.say("55", "send me both", json!({}));
    let uploads = door.uploads(2);
    eventually("an empty outbox", || outbox(&mut w, &bot).is_empty());
    door.uploads(2);
    for (bytes, name) in [(PNG, "plot.png"), (PDF, "report.pdf")] {
        let one = uploads.iter().filter(|(path, body)| {
            path == "/channels/55/messages"
                && has(body, bytes)
                && has(body, format!("filename=\"{name}\"").as_bytes())
                && has(body, b"\"enforce_nonce\":true")
        });
        assert_eq!(one.count(), 1, "{name}");
    }

    let (at, slack) = (home("files-slack"), Slack::start());
    let door = Door::before(&slack.base);
    let (_service, mut w, bot, _requests) = sending(&at, script(), "BATE_SLACK_API", &door.base);
    let tokens = json!({"token": Slack::BOT, "appToken": Slack::APP});
    pair(&mut w, &bot, "slack", tokens, |code| {
        slack.say(code, json!({}));
    });
    door.cut.store(1, Ordering::SeqCst);
    let ts = slack.say("send me both", json!({}));
    let uploads = door.uploads(4);
    eventually("an empty outbox", || outbox(&mut w, &bot).is_empty());
    door.uploads(4);
    for bytes in [PNG, PDF] {
        let one = uploads.iter().filter(|(_, body)| body == bytes);
        assert_eq!(one.count(), 1);
    }
    let shown: Vec<Value> = (uploads.iter())
        .filter(|(path, _)| path == "/files.completeUploadExternal")
        .map(|(_, body)| serde_json::from_slice(body).unwrap())
        .collect();
    assert_eq!(shown.len(), 2, "{shown:?}");
    for file in &shown {
        assert_eq!(file["channel_id"], Slack::DM, "{file}");
        assert_eq!(file["thread_ts"], json!(ts), "{file}");
        assert_eq!(file["files"][0]["id"], "F1", "{file}");
    }
}

#[test]
fn a_note_that_a_file_was_not_sent_goes_when_the_file_is_sent_after_all() {
    let (at, telegram) = (home("files-note"), Telegram::start());
    let door = Door::before(&telegram.base);
    let script = vec![sends(&["report.pdf"]), says("Done.")];
    let (_service, mut w, bot, _requests) = sending(&at, script, "BATE_TELEGRAM_API", &door.base);
    let token = json!({"token": Telegram::TOKEN});
    pair(&mut w, &bot, "telegram", token, |code| {
        telegram.say(7, code)
    });
    // Neither the file nor the note about it gets through.
    door.cut.store(usize::MAX, Ordering::SeqCst);
    *telegram.refuse.lock().unwrap() = "report.pdf".into();
    telegram.say(7, "send me the report");
    eventually("the file and the note given up", || {
        let rows = outbox(&mut w, &bot);
        rows.len() == 2 && rows.iter().all(|r| r["deadLettered"] == true)
    });
    door.cut.store(0, Ordering::SeqCst);
    telegram.refuse.lock().unwrap().clear();
    let file = outbox(&mut w, &bot)[0]["id"].clone();
    w.ok("retry_outbox", json!({"entryId": file}));
    eventually("an empty outbox", || outbox(&mut w, &bot).is_empty());
    door.uploads(1);
    let sent = telegram.sent.lock().unwrap();
    assert!(
        !sent.iter().any(|(_, t)| t.contains("report.pdf")),
        "{sent:?}"
    );
}

#[test]
fn a_file_that_may_not_leave_is_not_sent_and_the_chat_says_why() {
    let (at, telegram) = (home("files-refused"), Telegram::start());
    let door = Door::before(&telegram.base);
    let asked = [
        "link.pdf",
        ".keys/id.txt",
        "../outside.txt",
        "large.bin",
        "with-secret.txt",
        "packed.docx",
        "plot.png",
        "report.pdf",
        "plot.png",
        "report.pdf",
        "one-more.txt",
        "and-more.txt",
    ];
    let (_service, mut w, bot, requests) = sending(
        &at,
        vec![sends(&asked), says("Done.")],
        "BATE_TELEGRAM_API",
        &door.base,
    );
    let token = json!({"token": Telegram::TOKEN});
    pair(&mut w, &bot, "telegram", token, |code| {
        telegram.say(7, code)
    });
    let dir = bot_dir(&at, &bot);
    let secret = ["files", "secret", "48151623"].join("-");
    w.ok(
        "put_secret",
        json!({"bot": bot, "name": "shop", "site": "shop.example.com", "value": secret}),
    );
    std::os::unix::fs::symlink(dir.join("report.pdf"), dir.join("link.pdf")).unwrap();
    fs::create_dir(dir.join(".keys")).unwrap();
    fs::write(dir.join(".keys/id.txt"), "x").unwrap();
    fs::write(dir.join("../outside.txt"), "x").unwrap();
    let large = fs::File::create(dir.join("large.bin")).unwrap();
    large.set_len(50_000_001).unwrap();
    fs::write(dir.join("with-secret.txt"), format!("key={secret}\n")).unwrap();

    // A document packs its words, so that the secret is in none of its bytes.
    fs::create_dir(at.join("word")).unwrap();
    let words = format!(
        "<w:document><w:body><w:p><w:r><w:t>{secret} {secret}</w:t></w:r></w:p></w:body></w:document>"
    );
    fs::write(at.join("word/document.xml"), words).unwrap();
    let zip = Command::new("/usr/bin/zip")
        .args(["-qr", dir.join("packed.docx").to_str().unwrap(), "word"])
        .current_dir(&*at)
        .status();
    assert!(zip.unwrap().success());
    assert!(!has(
        &fs::read(dir.join("packed.docx")).unwrap(),
        secret.as_bytes()
    ));

    telegram.say(7, "send me all of it");
    let told = results(&requests);
    assert_eq!(told.len(), asked.len());
    let heard = || {
        let sent = telegram.sent.lock().unwrap();
        (sent.iter().map(|(_, text)| text.clone())).collect::<Vec<_>>()
    };
    // The pairing, seven refusals and the answer.
    eventually("every word to the chat", || heard().len() >= 9);
    let heard = heard();
    assert_eq!(heard.len(), 9, "{heard:?}");
    for (n, start, why) in [
        (0, "link.pdf was not sent: ", "link"),
        (1, "id.txt was not sent: ", "hidden"),
        (2, "outside.txt was not sent: ", "`..`"),
        (3, "large.bin was not sent: ", "at most 50.0 MB"),
        (4, "with-secret.txt was not sent: ", "a stored secret"),
        (5, "packed.docx was not sent: ", "a stored secret"),
        (10, "one-more.txt was not sent: ", "at most 10 files"),
    ] {
        let said = heard.iter().find(|text| text.starts_with(start));
        assert!(said.is_some_and(|s| s.contains(why)), "{start}{heard:?}");
        assert!(told[n].contains("Not sent"), "{}", told[n]);
    }
    assert!(!format!("{heard:?}{told:?}").contains(&secret));
    door.uploads(4);
}

#[test]
fn a_group_and_a_routine_ask_before_a_file_goes_unless_the_routine_may() {
    let (at, slack) = (home("files-asked"), Slack::start());
    let door = Door::before(&slack.base);
    let script = (0..4)
        .flat_map(|_| [sends(&["report.pdf"]), says("Done.")])
        .collect();
    let (_service, mut w, bot, _requests) = sending(&at, script, "BATE_SLACK_API", &door.base);
    let tokens = json!({"token": Slack::BOT, "appToken": Slack::APP});
    pair(&mut w, &bot, "slack", tokens, |code| {
        slack.say(code, json!({}));
    });
    w.ok(
        "set_channel",
        json!({"bot": bot, "kind": "slack", "allowGroups": true}),
    );
    let shown = |n: usize| -> Value {
        let (path, body) = door.uploads(2 * n).pop().unwrap();
        assert_eq!(path, "/files.completeUploadExternal");
        serde_json::from_slice(&body).unwrap()
    };
    let ended = |w: &mut Window| {
        w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "turn_end");
    };

    // In a group: asked with no way to allow more than this one.
    let ts = slack.say(
        "<@UBOT> send it",
        json!({"type": "app_mention", "channel_type": null, "channel": "C500"}),
    );
    let question = card(&mut w, &bot);
    let open = questions(&mut w, &bot)[0].clone();
    assert_eq!(
        open["title"], "Send the file report.pdf to the chat",
        "{open}"
    );
    assert_eq!(open["options"], json!(["Approve", "Deny"]), "{open}");
    assert!(door.taken.lock().unwrap().is_empty());
    let answer = json!({"bot": bot, "question": question, "choice": "Approve"});
    w.ok("answer", answer);
    ended(&mut w);
    let file = shown(1);
    assert_eq!(
        (&file["channel_id"], &file["thread_ts"]),
        (&json!("C500"), &json!(ts))
    );

    let mut routine = json!({"name": "Digest", "prompt": "summarize", "enabled": true,
        "webhook": true, "deliverChannel": "slack", "deliverChat": Slack::DM});
    let made = w.ok("set_routine", json!({"bot": bot, "routine": routine}))["routine"].clone();
    let run = json!({"bot": bot, "routineId": made["id"]});
    w.ok("run_routine", run.clone());
    let question = card(&mut w, &bot);
    w.ok(
        "answer",
        json!({"bot": bot, "question": question, "choice": "Deny"}),
    );
    ended(&mut w);
    assert_eq!(door.uploads(2).len(), 2);

    // The person lets this routine send files: nobody is asked.
    routine["id"] = made["id"].clone();
    routine["deliverFiles"] = json!(true);
    w.ok("set_routine", json!({"bot": bot, "routine": routine}));
    w.ok("run_routine", run);
    ended(&mut w);
    assert!(questions(&mut w, &bot).is_empty());
    assert_eq!(shown(2)["channel_id"], Slack::DM);
}

#[test]
fn a_file_that_waits_is_looked_at_again_and_an_unpaired_chat_gets_none() {
    let (at, telegram) = (home("files-waiting"), Telegram::start());
    let door = Door::before(&telegram.base);
    let script = (0..2)
        .flat_map(|_| [sends(&["report.pdf"]), says("Done.")])
        .collect();
    let (_service, mut w, bot, _requests) = sending(&at, script, "BATE_TELEGRAM_API", &door.base);
    let token = json!({"token": Telegram::TOKEN});
    pair(&mut w, &bot, "telegram", token, |code| {
        telegram.say(7, code)
    });
    let report = bot_dir(&at, &bot).join("report.pdf");
    let tried = |w: &mut Window| {
        eventually("a failed try", || {
            (outbox(w, &bot).iter())
                .any(|e| e["attempts"].as_u64() > Some(0) && e["deadLettered"] == false)
        });
    };

    door.cut.store(usize::MAX, Ordering::SeqCst);
    telegram.say(7, "send it");
    tried(&mut w);
    fs::write(&report, b"%PDF-1.4 something else").unwrap();
    eventually("why it did not go", || {
        let sent = telegram.sent.lock().unwrap();
        sent.iter().any(|(_, text)| {
            text == "report.pdf may not have arrived: it changed after the bot sent it."
        })
    });

    telegram.say(7, "send it again");
    tried(&mut w);
    w.ok(
        "remove_chat",
        json!({"bot": bot, "kind": "telegram", "chat": "7"}),
    );
    // The door stays shut: a try that was under way when the chat was let go may still end well.
    eventually("both given up", || {
        let all = outbox(&mut w, &bot);
        all.len() == 2 && all.iter().all(|e| e["deadLettered"] == true)
    });
    let why: Vec<_> = (outbox(&mut w, &bot).iter())
        .map(|e| e["lastError"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        why.iter().any(|w| w == "chat is no longer paired"),
        "{why:?}"
    );
}

#[test]
fn a_chat_let_go_while_its_turn_runs_gets_no_file_though_groups_are_on() {
    let (at, telegram) = (home("files-let-go"), Telegram::start());
    let door = Door::before(&telegram.base);
    let script = vec![
        tool_call_chunk("c0", "run", json!({"command": "touch here"})),
        sends(&["report.pdf"]),
        says("Done."),
    ];
    let (_service, mut w, bot, requests) = sending(&at, script, "BATE_TELEGRAM_API", &door.base);
    let token = json!({"token": Telegram::TOKEN});
    pair(&mut w, &bot, "telegram", token, |code| {
        telegram.say(7, code)
    });
    w.ok(
        "set_channel",
        json!({"bot": bot, "kind": "telegram", "allowGroups": true}),
    );
    telegram.say(7, "make it and send it");
    let question = card(&mut w, &bot);
    w.ok(
        "remove_chat",
        json!({"bot": bot, "kind": "telegram", "chat": "7"}),
    );
    w.ok(
        "answer",
        json!({"bot": bot, "question": question, "choice": "Approve"}),
    );
    requests.recv_timeout(TIMEOUT).unwrap();
    let told = results(&requests).pop().unwrap();
    assert!(told.contains("No chat waits for this turn"), "{told}");
    assert!(questions(&mut w, &bot).is_empty());
    assert!(outbox(&mut w, &bot).is_empty());
    assert!(door.taken.lock().unwrap().is_empty());
}

#[test]
fn an_installed_agent_is_told_that_no_chat_waits_for_its_turn() {
    let home = home("files-bridge");
    let _service = Service::start(&home);
    let mut w = Window::connect(&home);
    let (bot, bridge) = bridged_bot(&mut w, &home);
    fs::write(bot_dir(&home, &bot).join("report.pdf"), PDF).unwrap();
    let refused = bridge_tool(&bridge, "send_file", json!({"path": "report.pdf"}));
    assert_refused(&refused, "No chat waits for this turn");
    assert!(questions(&mut w, &bot).is_empty());
}
