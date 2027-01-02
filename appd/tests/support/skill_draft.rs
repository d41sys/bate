//! `draft_skill` and `save_skill`: a skill made from a conversation.

use super::*;

#[test]
fn a_chat_gives_a_draft_that_is_saved_as_the_person_left_it() {
    let home = home("skill-draft");
    let _service = Service::start(&home);
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    let folder = home.join("bots").join(&bot);
    let skills_of = |w: &mut Window| {
        let listed = w.ok("list_skills", json!({"bot": bot}));
        (listed["skills"].as_array().unwrap().iter())
            .map(|s| json!([s["name"], s["description"], s["enabled"]]))
            .collect::<Vec<_>>()
    };
    let none = w.err("draft_skill", json!({"bot": bot}));
    assert_eq!(none["code"], "no_draft", "{none}");

    say(&mut w, &bot, "n1", "hi");
    let before = w.ok("open_bot", json!({"bot": bot}))["history"].clone();
    // As it stands in a line of JSON.
    let answer =
        r"---\nname: plum-notes\ndescription: Notes on plums.\n---\n\n1. Look at the rows.";
    fs::write(folder.join("side-answer"), answer).unwrap();
    let draft = w.ok("draft_skill", json!({"bot": bot}));
    assert_eq!(
        draft,
        json!({"name": "plum-notes", "description": "Notes on plums.", "text": "1. Look at the rows."})
    );
    let after = w.ok("open_bot", json!({"bot": bot}))["history"].clone();
    assert_eq!(after, before, "the conversation is as it was");
    assert_eq!(
        skills_of(&mut w),
        Vec::<Value>::new(),
        "nothing is saved yet"
    );

    let mut skill = draft;
    skill["bot"] = json!(bot);
    skill["text"] = json!("1. Count the rows.");
    w.ok("save_skill", skill.clone());
    assert_eq!(
        skills_of(&mut w),
        [json!(["plum-notes", "Notes on plums.", true])]
    );
    let file = fs::read_to_string(folder.join("skills/plum-notes/SKILL.md")).unwrap();
    assert!(file.ends_with("\n\n1. Count the rows.\n"), "{file}");

    // A name that is taken, and a draft with a secret in it, also one of the bot it came from.
    let taken = w.err("save_skill", skill.clone());
    assert!(
        taken["error"].as_str().unwrap().contains("plum-notes"),
        "{taken}"
    );
    w.ok(
        "prompt",
        json!({"bot": bot, "nonce": "n2", "text": "secret gate shop.example"}),
    );
    let asked = w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "question");
    let question = asked["entry"]["question"].clone();
    w.ok(
        "answer_secret",
        json!({"bot": bot, "question": question, "value": "my-real-password"}),
    );
    w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "turn_end");
    let other = w.create_bot();
    for (to, text) in [
        (&bot, "Use my-real-password."),
        (&other, "Use my-real-password."),
        (
            &other,
            concat!("Use ghp_", "0123456789abcdefghij0123456789abcdef."),
        ),
    ] {
        let fields = json!({"bot": to, "name": "gate", "description": "d", "text": text});
        let refused = w.err("save_skill", fields);
        assert_eq!(refused["code"], "invalid_skill", "{refused}");
        assert!(!refused.to_string().contains("my-real"), "{refused}");
    }
    assert_eq!(skills_of(&mut w).len(), 1);

    fs::write(folder.join("side-answer"), "NOTHING").unwrap();
    assert_eq!(
        w.err("draft_skill", json!({"bot": bot}))["code"],
        "no_draft"
    );
}
