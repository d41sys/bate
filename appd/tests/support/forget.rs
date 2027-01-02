//! `forget_memory`: the words are gone from the notes, the transcript and the search, and only
//! what the person was shown goes.

use super::*;

/// What `forget_memory` takes to forget `text`, which was just shown.
pub(super) fn shown(w: &mut Window, bot: &str, text: &str) -> Value {
    let preview = w.ok(
        "forget_memory",
        json!({"bot": bot, "text": text, "dryRun": true}),
    );
    json!({"bot": bot, "text": text, "revision": preview["revision"]})
}

fn piece(words: &str) -> Value {
    json!({"choices": [{"index": 0, "delta": {"content": words}}]})
}

#[test]
fn forgotten_words_leave_the_transcript_and_the_search_and_the_window_is_told() {
    let home = home("forget-said");
    let (_service, mut w, bot, _requests) =
        own_engine(&home, vec![piece("In Đà Nẵng lives Zorblax.")]);
    let text = "Who lives in ĐÀ NẴNG?";
    w.ok("prompt", json!({"bot": bot, "nonce": "n1", "text": text}));
    turn_ended(&mut w);

    for words in ["đà nẵng", "zorblax"] {
        let args = shown(&mut w, &bot, words);
        let asked = w.send("forget_memory", args);
        let conversation = w.wait_for(|f| f["type"] == "history_changed")["conversation"].clone();
        assert!(conversation.is_string());
        let reply = w.wait_for(|f| f["type"] == "response" && f["id"] == asked.as_str());
        assert_eq!(reply["success"], true, "{reply}");
        let found = w.ok("search", json!({"text": words}));
        assert_eq!(found["hits"], json!([]), "{words}");
    }
    let said = history(&mut w, &bot);
    let whole = json!(said).to_string().to_lowercase();
    assert!(
        !whole.contains("nẵng") && !whole.contains("zorblax"),
        "{whole}"
    );
    let prompt = said.iter().find(|e| e["type"] == "prompt").unwrap();
    assert_eq!(prompt["text"], "Who lives in [forgotten by user]?");
    assert!(said.iter().any(|e| e["type"] == "turn_end"));
}

#[test]
fn a_forget_is_refused_when_something_else_has_the_words_since_it_was_shown() {
    let home = home("forget-stale");
    let _service = Service::start(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let write = |w: &mut Window, name: &str| {
        let text = "ÁNH likes tea";
        w.ok(
            "write_memory",
            json!({"bot": bot, "name": name, "text": text}),
        );
    };
    write(&mut w, "one.md");
    let args = shown(&mut w, &bot, "ánh");
    write(&mut w, "two.md");
    assert_eq!(refused(&mut w, "forget_memory", args), "stale_revision");
    assert_eq!(names_of(&mut w, &bot), ["one.md", "two.md"]);
    let unseen = json!({"bot": bot, "text": "ánh"});
    assert_eq!(refused(&mut w, "forget_memory", unseen), "bad_request");

    let args = shown(&mut w, &bot, "ánh");
    let gone = w.ok("forget_memory", args);
    assert_eq!(gone["removedNotes"], json!(["one.md", "two.md"]));
    assert!(names_of(&mut w, &bot).is_empty());
}

#[test]
fn a_note_that_cannot_be_kept_or_removed_is_not_said_to_be_gone() {
    let home = home("forget-left");
    let _service = Service::start(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    w.ok(
        "write_memory",
        json!({"bot": bot, "name": "tea.md", "text": "tea"}),
    );
    let notes = home.join("bots").join(&bot).join("memory");

    // Too large to keep a version of: nothing goes.
    fs::write(notes.join("big.md"), "tea ".repeat(300_000)).unwrap();
    let args = shown(&mut w, &bot, "tea");
    let id = w.send("forget_memory", args);
    let reply = w.wait_for(|f| f["type"] == "response" && f["id"] == id.as_str());
    assert_eq!(reply["success"], false, "{reply}");
    assert!(
        reply["error"].as_str().unwrap().contains("big.md"),
        "{reply}"
    );
    assert_eq!(names_of(&mut w, &bot), ["big.md", "tea.md"]);
    fs::remove_file(notes.join("big.md")).unwrap();

    // The folder lets nothing be removed: the note is there, and the answer says so.
    let args = shown(&mut w, &bot, "tea");
    fs::set_permissions(&notes, fs::Permissions::from_mode(0o500)).unwrap();
    let id = w.send("forget_memory", args);
    let reply = w.wait_for(|f| f["type"] == "response" && f["id"] == id.as_str());
    fs::set_permissions(&notes, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(reply["code"], "not_all_deleted", "{reply}");
    assert!(
        reply["error"].as_str().unwrap().contains("tea.md"),
        "{reply}"
    );
    assert_eq!(names_of(&mut w, &bot), ["tea.md"]);
}

#[test]
fn a_note_too_large_to_keep_a_version_of_is_not_written_over() {
    let home = home("note-large");
    let _service = Service::start(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let mut args = json!({"bot": bot, "name": "big.md", "text": "a"});
    w.ok("write_memory", args.clone());
    let file = home.join("bots").join(&bot).join("memory/big.md");
    let large = "tea ".repeat(300_000);
    fs::write(&file, &large).unwrap();
    args["text"] = json!("short");
    assert_eq!(refused(&mut w, "write_memory", args), "bad_request");
    assert_eq!(fs::read_to_string(&file).unwrap(), large);
}
