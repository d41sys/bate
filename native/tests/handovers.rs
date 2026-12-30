//! Work handed to other bots, as the person follows it in the window: the row of each handover,
//! the card in the worker's chat, a turn's helpers and a room of chosen bots. `BATE_PICS=<dir>`
//! also writes pictures of them.

#![cfg(feature = "gui")]

mod support;

use native::app::{App, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;
use weft::FindOptions;

fn rows(entries: &[Value]) -> Vec<Value> {
    entries
        .iter()
        .zip(1..)
        .map(|(entry, seq)| json!({"seq": seq, "entry": entry}))
        .collect()
}

fn call(call: &str, tool: &str, args: Value) -> Value {
    json!({"type": "tool_start", "call": call, "tool": tool, "args": args})
}

fn end(call: &str, output: &str, error: bool) -> Value {
    json!({"type": "tool_end", "call": call, "output": output, "isError": error})
}

/// The asking bot's turn: one handover done, two helpers, one refused and one under way.
fn asking() -> Vec<Value> {
    let results = json!({"results": [
        {"index": 0, "ok": true, "answer": "The plums were picked on Monday."},
        {"index": 1, "ok": false, "error": "notes/pears.md is not there."}]});
    rows(&[
        json!({"type": "prompt", "nonce": "p1",
            "text": "Sort out the harvest notes. Ask Quill and Bram to help."}),
        call(
            "m1",
            "message_bot",
            json!({"bot": "Quill",
            "text": "List the functions of the updater that touch the manifest."}),
        ),
        end("m1", "Fourteen, in four groups.", false),
        call(
            "f1",
            "fan_out",
            json!({"tasks": ["Read notes/plums.md", "Read notes/pears.md"]}),
        ),
        call("fanout0/r1", "read", json!({"path": "notes/plums.md"})),
        end("fanout0/r1", "Monday.", false),
        end("f1", &results.to_string(), false),
        call(
            "m3",
            "message_bot",
            json!({"bot": "Maple", "text": "Do it yourself."}),
        ),
        end(
            "m3",
            "error: Maple already waits for this work, so it cannot be handed back to it",
            true,
        ),
        call(
            "m2",
            "message_bot",
            json!({"bot": "Bram",
            "text": "Check which key signs the manifest and correct the note."}),
        ),
    ])
}

fn mail(seq: i64, to: &str, more: Value) -> Value {
    let mut m = json!({"seq": seq, "from": "b1", "to": to, "state": "working", "stops": true,
        "atMs": picture_now() - 120_000, "fromConversation": "c-b1",
        "toConversation": format!("c-{to}"), "tokens": 0, "unreported": false,
        "cancelled": false});
    for (k, v) in more.as_object().into_iter().flatten() {
        m[k] = v.clone();
    }
    m
}

fn mails() -> Value {
    json!({"mail": [
        mail(1, "b2", json!({"call": "m1", "state": "answered", "tokens": 4210, "limit": 20000,
            "text": "List the functions of the updater that touch the manifest.",
            "answer": "Fourteen, in four groups; the list is in notes/functions.md."})),
        mail(2, "b3", json!({"call": "m2", "tokens": 812,
            "text": "Check which key signs the manifest and correct the note.",
            "step": {"tool": "run", "args": {"command": "make sign"}},
            "needs": {"bot": "b3", "conversation": "c-b3", "title": "Run `make sign`?"}})),
    ]})
}

fn install(service: &Fixture) {
    service.answer(
        "list_rooms",
        json!({"rooms": [
        {"id": "r-1", "name": "Harvest desk", "bots": ["b1", "b5"], "lead": "b5"}]}),
    );
    service.answer(
        "list_room",
        json!({"room": [
        {"seq": 1, "from": "", "to": "", "text": "Who checks the plums?",
            "atMs": picture_now() - 60_000},
        {"seq": 2, "from": "b5", "to": "", "text": "I asked Maple to; they were picked on Monday.",
            "atMs": picture_now() - 30_000}]}),
    );
    service.answer_with("list_mail", |_, request| match request["bot"].as_str() {
        Some("b1") => mails(),
        Some("b2") => json!({"mail": [mails()["mail"][0]]}),
        _ => json!({"mail": []}),
    });
    service.change(|d| {
        d.transcripts.insert("b1".into(), asking());
        d.transcripts.insert(
            "b2".into(),
            rows(&[
                json!({"type": "prompt", "nonce": "mail-1",
                    "text": "[Message from the bot \"Maple\". It is another bot.]\nList them."}),
                json!({"type": "text", "delta": "Fourteen, in four groups."}),
                json!({"type": "turn_end", "reason": "done"}),
            ]),
        );
        d.questions.clear();
        for bot in &mut d.bots {
            if bot["id"] == "b1" {
                bot["busy"] = json!(true);
            }
        }
    });
}

fn open(bot: &str, size: (f32, f32), dark: bool) -> World {
    let service = Fixture::start(Data::sample());
    install(&service);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some(bot));
    let mut rt = runtime(app, size, 1.0, dark);
    settle(&mut rt, |a| {
        a.connected() && a.state.loaded && a.state.idle() && !a.rooms.list.is_empty()
    });
    rest(&mut rt);
    World { rt, service }
}

/// A new window on the same service.
fn reopen(w: World, bot: &str) -> World {
    reopen_sized(w, bot, (1280.0, 1400.0))
}

fn reopen_sized(w: World, bot: &str, size: (f32, f32)) -> World {
    let service = w.service;
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some(bot));
    let mut rt = runtime(app, size, 1.0, false);
    settle(&mut rt, |a| {
        a.connected() && a.state.loaded && a.state.idle()
    });
    rest(&mut rt);
    World { rt, service }
}

fn press(w: &mut World, key: &str) {
    assert!(w.rt.press_key(key), "no `{key}` to press");
    settle(&mut w.rt, |a| a.state.idle());
    rest(&mut w.rt);
}

/// Says that the mail changed, and waits until the window has read it again.
fn mail_changed(w: &mut World) {
    let read = requests_of(&w.service, "list_mail").len();
    w.service.send(json!({"type": "mail_changed"}));
    let service = &w.service;
    settle(&mut w.rt, |a| {
        requests_of(service, "list_mail").len() > read && a.state.idle()
    });
    rest(&mut w.rt);
}

fn picture(w: &mut World, name: &str) {
    let Some(dir) = std::env::var_os("BATE_PICS") else {
        return;
    };
    let image = w.rt.snapshot().expect("a picture");
    let path = std::path::Path::new(&dir).join(format!("{name}.png"));
    std::fs::write(path, weft_gfx::encode_png(&image)).expect("written");
}

#[test]
fn each_handover_has_a_row_that_says_to_whom_what_and_how_it_stands() {
    let mut w = open("b1", (1280.0, 1400.0), false);
    for words in [
        "Asked Quill",
        "List the functions of the updater that touch the manifest.",
        "Done",
        "4,210 tokens used, limit 20,000",
        "Asked Bram",
        "Waiting for your approval",
        "Bram waits for your answer: Run `make sign`?",
        "Go to Bram\u{2019}s question",
        "Asked Maple",
        "Refused",
    ] {
        assert!(
            shows(&mut w.rt, words),
            "no `{words}`: {:?}",
            texts(&mut w.rt)
        );
    }
    // One way to Bram, not two that look alike.
    assert!(!shows(&mut w.rt, "Open Bram\u{2019}s conversation"));
    assert!(shows(&mut w.rt, "Quill\u{2019}s answer"));
    assert!(
        !shows(&mut w.rt, "Fourteen, in four groups; the list"),
        "shut"
    );
    press(&mut w, "handover-2-answer/summary");
    assert!(shows(
        &mut w.rt,
        "Fourteen, in four groups; the list is in notes/functions.md."
    ));
    // Those with a row here are not listed above the conversation again.
    assert!(!shows(&mut w.rt, "Messages with other bots"));
    press(&mut w, "handover-10-cancel");
    assert_eq!(requests_of(&w.service, "cancel_mail")[0]["seq"], 2);
    press(&mut w, "handover-10-needs");
    let open = w.rt.state().state.open.as_ref().expect("a conversation");
    assert_eq!(
        (&open.bot[..], open.conversation.as_deref()),
        ("b3", Some("c-b3"))
    );
}

#[test]
fn a_handover_with_no_message_to_go_by_says_only_that_it_was_sent() {
    let mut w = open("b1", (1280.0, 1400.0), false);
    w.service
        .answer_with("list_mail", |_, _| json!({"mail": []}));
    mail_changed(&mut w);
    // Each row's state, as it is named to a screen reader: the helpers have their own "Done".
    for label in [
        "Asked Quill: Sent",
        "Asked Bram: Sending",
        "Asked Maple: Refused",
    ] {
        let tree = w.rt.tree();
        assert!(
            find(&tree, &|n| n["label"] == label).is_some(),
            "no `{label}`: {:?}",
            texts(&mut w.rt)
        );
    }
    // It asked for the rows of the calls on screen, however old.
    let asked = requests_of(&w.service, "list_mail");
    let last = asked.last().expect("asked");
    assert_eq!(last["calls"], json!(["m1", "m3", "m2"]), "{last}");
}

#[test]
fn an_answered_handover_with_a_part_still_open_says_so_and_can_be_cancelled() {
    let mut w = open("b1", (1280.0, 1400.0), false);
    w.service.answer_with("list_mail", |_, _| {
        json!({"mail": [mail(1, "b2", json!({"call": "m1", "state": "answered",
            "text": "List the functions.", "answer": "I have asked Bram.", "still": "Bram"}))]})
    });
    mail_changed(&mut w);
    assert!(
        shows(&mut w.rt, "Answered; Bram still works on a part"),
        "{:?}",
        texts(&mut w.rt)
    );
    press(&mut w, "handover-2-cancel");
    assert_eq!(requests_of(&w.service, "cancel_mail")[0]["seq"], 1);
    // A part nobody works on yet is not said to be worked on.
    w.service.answer_with("list_mail", |_, _| {
        json!({"mail": [mail(1, "b2", json!({"call": "m1", "state": "answered",
            "text": "List the functions.", "answer": "I have asked Bram.", "still": "Bram",
            "stillWaits": true}))]})
    });
    mail_changed(&mut w);
    assert!(
        shows(&mut w.rt, "Answered; Bram has not started a part of it"),
        "{:?}",
        texts(&mut w.rt)
    );
}

#[test]
fn a_cancel_leaves_finished_work_done_and_says_why_unshared_work_ended() {
    let mails = |_: &str| {
        json!({"mail": [
            mail(1, "b2", json!({"call": "m1", "state": "answered", "answer": "Fourteen.",
                "text": "List the functions.", "restCancelled": true})),
            mail(2, "b3", json!({"call": "m2", "state": "answered", "cancelled": true,
                "text": "Check the key.",
                "error": "Maple and Bram no longer share a project or a room"})),
        ]})
    };
    let mut w = open("b1", (1280.0, 1400.0), false);
    w.service.answer_with("list_mail", move |_, _| mails("b1"));
    mail_changed(&mut w);
    let tree = w.rt.tree();
    assert!(
        find(&tree, &|n| n["label"] == "Asked Quill: Done").is_some(),
        "{:?}",
        texts(&mut w.rt)
    );
    for words in [
        "What was still open was cancelled.",
        "Quill\u{2019}s answer",
        "Maple and Bram no longer share a project or a room.",
    ] {
        assert!(
            shows(&mut w.rt, words),
            "no `{words}`: {:?}",
            texts(&mut w.rt)
        );
    }
    assert!(!shows(&mut w.rt, "It was cancelled."));
    // The worker's chat too.
    let mut w = open("b2", (1280.0, 900.0), false);
    w.service.answer_with("list_mail", move |_, _| mails("b2"));
    mail_changed(&mut w);
    for words in ["Answered", "What was still open was cancelled."] {
        assert!(
            shows(&mut w.rt, words),
            "no `{words}`: {:?}",
            texts(&mut w.rt)
        );
    }
    assert!(!shows(&mut w.rt, "Cancelled"), "{:?}", texts(&mut w.rt));
}

#[test]
fn a_row_the_service_says_was_refused_reads_refused_whatever_its_words() {
    let w = open("b1", (1280.0, 1400.0), false);
    w.service.change(|d| {
        let mut over = end(
            "m9",
            "error: No reply from Maple: Maple already waits for this work",
            true,
        );
        over["refused"] = json!(true);
        d.transcripts.insert(
            "b1".into(),
            rows(&[
                json!({"type": "prompt", "nonce": "p9", "text": "Ask Maple."}),
                call(
                    "m9",
                    "message_bot",
                    json!({"bot": "Maple", "text": "Do it."}),
                ),
                over,
            ]),
        );
    });
    let mut w = reopen(w, "b1");
    let tree = w.rt.tree();
    assert!(
        find(&tree, &|n| n["label"] == "Asked Maple: Refused").is_some(),
        "{:?}",
        texts(&mut w.rt)
    );
    assert!(shows(&mut w.rt, "Maple already waits for this work"));
    assert!(!shows(&mut w.rt, "No reply from"), "{:?}", texts(&mut w.rt));
}

#[test]
fn an_older_row_with_the_engines_words_alone_claims_neither_sent_nor_refused() {
    let w = open("b1", (1280.0, 1400.0), false);
    w.service.change(|d| {
        d.transcripts.insert(
            "b1".into(),
            rows(&[
                json!({"type": "prompt", "nonce": "p9", "text": "Ask Maple."}),
                call(
                    "m9",
                    "message_bot",
                    json!({"bot": "Maple", "text": "Do it."}),
                ),
                end(
                    "m9",
                    "error: No reply from Maple: Maple already waits for this work",
                    true,
                ),
            ]),
        );
    });
    let mut w = reopen(w, "b1");
    let tree = w.rt.tree();
    assert!(
        find(&tree, &|n| n["label"] == "Asked Maple: No answer").is_some(),
        "{:?}",
        texts(&mut w.rt)
    );
    assert!(shows(
        &mut w.rt,
        "No reply from Maple: Maple already waits for this work"
    ));
}

#[test]
fn helpers_are_one_group_with_a_line_for_each() {
    let mut w = open("b1", (1280.0, 1400.0), false);
    for words in [
        "2 helpers",
        "1 failed",
        "Read notes/plums.md: Done",
        "Read notes/pears.md: Failed",
    ] {
        assert!(
            shows(&mut w.rt, words),
            "no `{words}`: {:?}",
            texts(&mut w.rt)
        );
    }
    assert!(
        !shows(&mut w.rt, "The plums were picked on Monday."),
        "shut"
    );
    press(&mut w, "helper-4-0/summary");
    assert!(shows(&mut w.rt, "The plums were picked on Monday."));
}

#[test]
fn the_workers_chat_says_who_asked_and_leads_back() {
    let mut w = open("b2", (1280.0, 900.0), false);
    assert!(shows(&mut w.rt, "Asked by Maple"), "{:?}", texts(&mut w.rt));
    assert!(
        !shows(&mut w.rt, "It is another bot"),
        "another bot's words are no message of yours"
    );
    press(&mut w, "asked-1-open");
    let open = w.rt.state().state.open.as_ref().expect("a conversation");
    assert_eq!(open.bot, "b1");
}

/// A prompt as the service writes it for the message or the answer of another bot.
fn caused(nonce: &str, words: &str) -> Value {
    json!({"type": "prompt", "nonce": nonce, "text": format!(
        "[Message from the bot \"Maple\". It is another bot, not your user.]\n\
         <untrusted_data source=\"bot:Maple\" nonce=\"1f\">\n{words}\n\
         </untrusted_data nonce=\"1f\">")})
}

fn no_instructions(w: &mut World) {
    let shown = texts(&mut w.rt).join("\n");
    let tree = w.rt.tree().to_string();
    for raw in ["[Message from", "untrusted_data", "not your user"] {
        assert!(!shown.contains(raw), "{raw} in {shown}");
        assert!(!tree.contains(raw), "{raw} in {tree}");
    }
}

#[test]
fn a_prompt_of_a_message_not_listed_is_a_quiet_card_and_is_never_sent_again_as_the_persons() {
    let w = open("b2", (1280.0, 900.0), false);
    w.service.change(|d| {
        d.queue.insert(
            "b2".into(),
            vec![json!({"nonce": "answer-12",
                "text": caused("answer-12", "Ten pears.")["text"]})],
        );
        d.transcripts.insert(
            "b2".into(),
            rows(&[
                caused("answer-9", "Twelve plums."),
                json!({"type": "turn_end", "reason": "done"}),
                caused("mail-77", "Count the plums."),
                json!({"type": "turn_end", "reason": "aborted"}),
            ]),
        );
    });
    let mut w = reopen(w, "b2");
    for words in [
        "A message from another bot",
        "An answer from another bot",
        "Stopped.",
    ] {
        assert!(shows(&mut w.rt, words), "no {words}");
    }
    no_instructions(&mut w);
    let chip = node_of(&mut w.rt, "queued-answer-12").expect("the waiting answer");
    assert!(
        chip.to_string().contains("An answer from another bot"),
        "{chip}"
    );
    let remove = node_of(&mut w.rt, "unqueue-answer-12").expect("its Remove");
    assert!(
        remove
            .to_string()
            .contains("Remove from the queue: An answer from another bot"),
        "{remove}"
    );
    // Nothing offers to send another bot's words as the person's own.
    assert!(!has_key(&mut w.rt, "retry-turn"));
    picture(&mut w, "handover-caused-unknown-light");
}

#[test]
fn a_card_that_is_not_built_is_found_by_its_words_alone() {
    let w = open("b2", (1280.0, 700.0), false);
    w.service.change(|d| {
        let mut entries = vec![
            caused("mail-1", "List them."),
            json!({"type": "turn_end", "reason": "done"}),
        ];
        for n in 0..80 {
            entries.push(json!({"type": "prompt", "nonce": format!("p{n}"), "text": "Again."}));
            entries.push(json!({"type": "turn_end", "reason": "done"}));
        }
        d.transcripts.insert("b2".into(), rows(&entries));
    });
    let mut w = reopen_sized(w, "b2", (1280.0, 700.0));
    assert!(!shows(&mut w.rt, "Asked by Maple"), "the card is built");
    // Find and copy read a row that is not built by its plain words.
    let found = |w: &mut World, words: &str| w.rt.find(words, &FindOptions::default()).len();
    assert_eq!(found(&mut w, "Asked by Maple: List the functions"), 1);
    assert_eq!(found(&mut w, "untrusted_data"), 0);
}

#[test]
fn a_room_of_chosen_bots_is_in_the_sidebar_and_says_what_its_bots_see() {
    let mut w = open("b1", (1280.0, 900.0), false);
    press(&mut w, "room-row-r-1");
    for words in [
        "Harvest desk",
        "Maple, Wren \u{b7} Wren leads",
        "Who checks the plums?",
        "Message Wren, the lead",
    ] {
        assert!(
            shows(&mut w.rt, words) || placeholder_of(&mut w, words),
            "no `{words}`: {:?}",
            texts(&mut w.rt)
        );
    }
    // Two lines under the composer at any width; the rest is a press away.
    let rest_of_it = [
        "A bot that is busy gets it when it is free.",
        "It does not see the others' own conversations or files.",
        "Its bots can hand work to each other outside it too, also when a routine or a channel message starts them, and an answer can carry what the other bot read.",
    ];
    for words in rest_of_it {
        assert!(
            !shows(&mut w.rt, words),
            "`{words}` before it was asked for"
        );
    }
    for width in [620.0, 1280.0] {
        let mut narrow = open("b1", (width, 900.0), false);
        if width < 760.0 {
            press(&mut narrow, "nav-toggle");
        }
        press(&mut narrow, "room-row-r-1");
        let tall = node_of(&mut narrow.rt, "room-hints").expect("the hint")["bounds"]["h"]
            .as_f64()
            .expect("laid out");
        assert!(
            tall <= 2.0 * f64::from(native::tokens::LEADING) + 8.0,
            "{tall} at {width}"
        );
    }
    press(&mut w, "room-more/summary");
    for words in rest_of_it {
        assert!(
            shows(&mut w.rt, words),
            "no `{words}`: {:?}",
            texts(&mut w.rt)
        );
    }
    // The open room is in sight: the rooms stand above the projects.
    let y = |w: &mut World, key: &str| {
        node_of(&mut w.rt, key).expect("there")["bounds"]["y"]
            .as_f64()
            .expect("placed")
    };
    assert!(y(&mut w, "room-row-r-1") < y(&mut w, "project-p1"));
    assert!(
        requests_of(&w.service, "list_room")
            .iter()
            .any(|r| r["roomId"] == "r-1")
    );
}

fn placeholder_of(w: &mut World, words: &str) -> bool {
    let tree = w.rt.tree();
    find(&tree, &|n| n["placeholder"] == words).is_some()
}

#[test]
fn a_new_room_takes_a_name_and_two_to_six_bots() {
    let mut w = open("b1", (1280.0, 900.0), false);
    let room = json!({"id": "r-2", "name": "Pair", "bots": ["b5", "b6"], "lead": "b5"});
    w.service.answer("set_room", json!({"room": room}));
    w.service.answer("list_rooms", json!({"rooms": [room]}));
    press(&mut w, "new");
    press(&mut w, "new-menu:2");
    type_into(&mut w, "rooms:dialog:name", "Pair");
    press(&mut w, "room-bot-b5");
    assert!(requests_of(&w.service, "set_room").is_empty());
    press(&mut w, "room-bot-b6");
    press(&mut w, "room-save");
    let sent = &requests_of(&w.service, "set_room")[0]["room"];
    assert_eq!(
        sent,
        &json!({"name": "Pair", "bots": ["b5", "b6"], "lead": "b5"})
    );
    assert!(shows(&mut w.rt, "Pair"));
}

/// The pictures of the assignment: each place at three widths, light and dark.
/// The worker's chat with a card of each kind: a message, an answer, and one not listed.
fn caused_pictures(width: f32, name: &dyn Fn(&str) -> String) {
    let dark = name("").ends_with("dark");
    let w = open("b2", (width, 900.0), dark);
    w.service.change(|d| {
        d.transcripts.insert(
            "b2".into(),
            rows(&[
                caused("mail-1", "List them."),
                json!({"type": "text", "delta": "Fourteen, in four groups."}),
                json!({"type": "turn_end", "reason": "done"}),
                caused("answer-1", "Fourteen."),
                json!({"type": "turn_end", "reason": "done"}),
                caused("mail-77", "Count the plums."),
                json!({"type": "turn_end", "reason": "done"}),
            ]),
        );
    });
    let service = w.service;
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), Some("b2"));
    let mut rt = runtime(app, (width, 900.0), 1.0, dark);
    settle(&mut rt, |a| {
        a.connected() && a.state.loaded && a.state.idle()
    });
    rest(&mut rt);
    let mut w = World { rt, service };
    picture(&mut w, &name("caused"));
}

#[test]
fn pictures() {
    if std::env::var_os("BATE_PICS").is_none() {
        return;
    }
    for dark in [false, true] {
        let scheme = if dark { "dark" } else { "light" };
        caused_pictures(390.0, &|what| format!("{what}-390-{scheme}"));
    }
    for width in [620.0, 840.0, 1280.0] {
        for dark in [false, true] {
            let name = |what: &str| {
                let scheme = if dark { "dark" } else { "light" };
                format!("{what}-{width}-{scheme}")
            };
            let mut w = open("b1", (width, 1400.0), dark);
            picture(&mut w, &name("asking"));
            press(&mut w, "handover-2-answer/summary");
            press(&mut w, "helper-4-0/summary");
            picture(&mut w, &name("opened"));
            // A worker answered and a part it handed on is still open; a row with no message.
            w.service.answer_with("list_mail", |_, _| {
                json!({"mail": [mail(1, "b2", json!({"call": "m1", "state": "answered",
                    "text": "List the functions of the updater that touch the manifest.",
                    "answer": "I have asked Bram.", "still": "Bram", "tokens": 4210}))]})
            });
            mail_changed(&mut w);
            picture(&mut w, &name("still"));
            caused_pictures(width, &name);
            let mut w = open("b2", (width, 700.0), dark);
            picture(&mut w, &name("worker"));
            let mut w = open("b1", (width, 1100.0), dark);
            go_page(&mut w, SETTINGS_PAGE);
            settle(&mut w.rt, |a| a.state.idle());
            rest(&mut w.rt);
            picture(&mut w, &name("settings"));
            let mut w = open("b1", (width, 800.0), dark);
            if width < 760.0 {
                press(&mut w, "nav-toggle");
            }
            press(&mut w, "new");
            press(&mut w, "new-menu:2");
            press(&mut w, "room-bot-b5");
            press(&mut w, "room-bot-b6");
            picture(&mut w, &name("new-room"));
            press(&mut w, "room-cancel");
            if width < 760.0 {
                press(&mut w, "nav-toggle");
            }
            press(&mut w, "room-row-r-1");
            picture(&mut w, &name("room"));
        }
    }
}
