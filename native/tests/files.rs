//! Files and links: files held over the chat and the panels and links of the window, run as
//! scripts against the built program and the made-up service. `WEFT_UPDATE_SNAPSHOTS=1` writes the
//! pictures again; `WEFT_NO_GPU=1` skips them (the trees are still compared).

#![cfg(feature = "gui")]

mod support;

#[test]
fn files_held_over_the_chat_look_as_they_did() {
    if std::env::var_os("WEFT_NO_GPU").is_some() {
        return;
    }
    support::run_script("files/drop", &["--snapshots", "tests/snapshots"]);
}

#[test]
fn the_panels_and_links_of_the_window_are_asked_for_and_answered() {
    support::run_script("files/panels", &["--snapshots", "tests/snapshots"]);
}
