//! The scripts of `scripts/` run against the built program, with the made-up service, and their
//! snapshots are compared with the goldens of `tests/snapshots`: those pictures and trees are
//! what the window looks like. `WEFT_UPDATE_SNAPSHOTS=1 cargo test -p native` writes them again;
//! `WEFT_NO_GPU=1` skips the pictures (the trees are still compared).

use std::process::Command;

fn run(name: &str, flags: &[&str]) {
    let script = format!("scripts/{name}.weft");
    let out = Command::new(env!("CARGO_BIN_EXE_native"))
        .args(["--script", &script, "--scale", "1"])
        .args(flags)
        .output()
        .expect("the program starts");
    assert!(
        out.status.success(),
        "{script} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn the_conversation_in_the_light_appearance_looks_as_it_did() {
    run("light", &[]);
}

#[test]
fn the_conversation_in_the_dark_appearance_looks_as_it_did() {
    run("dark", &[]);
}

#[test]
fn a_reply_pointed_at_and_a_message_box_written_in_look_as_they_did() {
    run("hover", &[]);
}

#[test]
fn a_replys_markdown_looks_as_it_did() {
    run("markdown", &[]);
}

#[test]
fn a_question_looks_as_the_approval_card_does() {
    run("approval", &[]);
}

#[test]
fn messages_that_wait_look_as_the_queue_does() {
    run("queue", &[]);
}

#[test]
fn messages_that_are_held_say_so_and_offer_to_go() {
    run("queue-paused", &["--queue-paused"]);
}

#[test]
fn a_bots_mascot_looks_as_it_did_where_it_is_shown() {
    run("mascot", &["--bot-settings"]);
}

#[test]
fn the_today_screen_looks_as_it_did() {
    run("today", &["--today"]);
}

#[test]
fn what_shows_under_a_message_of_the_person_looks_as_the_tray_does() {
    run("tray", &[]);
}

#[test]
fn a_turn_that_failed_and_one_at_its_limit_look_as_they_did() {
    run("turns", &[]);
}

#[test]
fn a_secret_that_is_asked_for_looks_as_the_card_does() {
    run("secret", &["--secret"]);
}

#[test]
fn the_model_list_looks_as_it_did() {
    run("model", &[]);
}

#[test]
fn a_tip_looks_as_it_did() {
    run("tip", &[]);
}

#[test]
fn the_conversation_list_looks_as_it_did() {
    run("conversations", &[]);
}

#[test]
fn every_script_in_the_folder_is_run_by_a_test() {
    let mut names: Vec<String> = std::fs::read_dir("scripts")
        .expect("the scripts folder")
        .map(|e| e.expect("an entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "weft"))
        .map(|p| {
            p.file_stem()
                .expect("a name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "approval",
            "conversations",
            "dark",
            "hover",
            "light",
            "markdown",
            "mascot",
            "model",
            "model-effort",
            "queue",
            "queue-paused",
            "secret",
            "tip",
            "today",
            "tray",
            "turns"
        ],
        "add a test for the script (or remove it)"
    );
}

#[test]
fn the_thinking_efforts_select_looks_as_it_did() {
    run("model-effort", &[]);
}
