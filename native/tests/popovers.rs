//! What floats over the window, as weft's overlays: the lists of the two chips, the menu that
//! a title opens, and the tooltips on the controls that have a `data-tip` in the page. The runtime
//! is run with no window; a press, a key and the resting pointer are what a person does.

mod support;

use native::app::{Popover, Screen};
use serde_json::Value;
use support::*;
use weft::KeyEvent;

const WINDOW: (f32, f32) = (1180.0, 760.0);

fn key(w: &mut World, name: &str) -> bool {
    let handled = w.rt.key_down(&KeyEvent::new(name));
    w.rt.finish_rows();
    handled
}

fn focused(w: &mut World) -> String {
    w.rt.focused()
        .map(|k| k.as_str().to_owned())
        .unwrap_or_default()
}

/// What a tooltip says on the element `key`; none when it has none.
fn tip(w: &mut World, key: &str) -> Option<String> {
    node_of(&mut w.rt, key)?["tooltip"]
        .as_str()
        .map(str::to_owned)
}

/// The words of the tooltip that is on screen, after the pointer rested on `key`.
fn hover(w: &mut World, key: &str) -> Option<String> {
    let at = by_key(&mut w.rt, key);
    w.rt.pointer_move(at.x + at.w / 2.0, at.y + at.h / 2.0);
    w.rt.advance(0.3);
    assert!(
        node_of(&mut w.rt, "weft-tooltip").is_none(),
        "{key}: not before the delay"
    );
    w.rt.advance(0.5);
    let words = find_texts(&node_of(&mut w.rt, "weft-tooltip")?);
    // The pointer goes away: the tip goes.
    w.rt.pointer_move(WINDOW.0 - 2.0, WINDOW.1 - 2.0);
    w.rt.advance(1.0);
    assert!(node_of(&mut w.rt, "weft-tooltip").is_none(), "{key}: gone");
    Some(words)
}

fn find_texts(node: &Value) -> String {
    let mut said = Vec::new();
    fn walk(node: &Value, said: &mut Vec<String>) {
        if let Some(t) = node["text"].as_str() {
            said.push(t.to_owned());
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, said);
        }
    }
    walk(node, &mut said);
    said.join(" ")
}

// ---- The lists of the chips ----

#[test]
fn the_model_list_is_over_its_chip_and_ends_where_the_chip_ends() {
    let mut w = opened("b1");
    press(&mut w, "model-chip");
    let chip = by_key(&mut w.rt, "model-chip");
    let list = by_key(&mut w.rt, "model-popover");
    let node = node_of(&mut w.rt, "model-popover").expect("the list");
    assert_eq!(node["overlay"], true);
    assert_eq!(
        node["side"], "top",
        "the chip is at the foot: the list is over it"
    );
    assert!(
        list.y + list.h <= chip.y + 0.5,
        "the list ends over the chip: {list:?} {chip:?}"
    );
    close(
        chip.y - (list.y + list.h),
        native::tokens::SPACE_2,
        "the gap is `bottom: calc(100% + var(--space-2))`",
    );
    close(
        list.x + list.w,
        chip.x + chip.w,
        "the list's end is the chip's (`right: 0`)",
    );
}

#[test]
fn the_conversations_list_is_under_its_chip_and_ends_where_the_chip_ends() {
    let mut w = opened("b1");
    press(&mut w, "conversation-chip");
    let chip = by_key(&mut w.rt, "conversation-chip");
    let list = by_key(&mut w.rt, "conversations-popover");
    let node = node_of(&mut w.rt, "conversations-popover").expect("the list");
    assert_eq!(node["side"], "bottom");
    close(
        list.y - (chip.y + chip.h),
        native::tokens::SPACE_1,
        "the gap is `top: calc(100% + var(--space-1))`",
    );
    close(list.x + list.w, chip.x + chip.w, "the end is the chip's");
}

#[test]
fn a_list_stays_in_the_window_and_is_no_taller_than_the_room_it_has() {
    for chip in ["conversation-chip", "model-chip"] {
        let mut w = page_sized((900.0, 340.0));
        press(&mut w, chip);
        let list = by_key(
            &mut w.rt,
            if chip == "model-chip" {
                "model-popover"
            } else {
                "conversations-popover"
            },
        );
        assert!(
            list.x >= 0.0 && list.y >= 0.0 && list.x + list.w <= 900.0 && list.y + list.h <= 340.0,
            "{chip}: {list:?} is inside the window"
        );
    }
}

#[test]
fn the_focus_goes_into_a_list_when_it_opens_and_back_to_where_it_was_when_it_goes() {
    let mut w = opened("b1");
    // The box takes the focus once the conversation is built: let that be done before looking.
    w.rt.finish_rows();
    w.rt.finish_rows();
    let before = focused(&mut w);
    press(&mut w, "model-chip");
    assert_eq!(focused(&mut w), "model-search");
    assert!(key(&mut w, "Escape"));
    assert_eq!(w.rt.state().popover, None);
    assert_eq!(focused(&mut w), before, "the focus is where it was");
    press(&mut w, "conversation-chip");
    assert!(
        focused(&mut w).starts_with("talk-pick-"),
        "the first row of the list: {}",
        focused(&mut w)
    );
    assert!(key(&mut w, "Escape"));
    assert_eq!(focused(&mut w), before);
}

#[test]
fn escape_puts_away_the_actions_of_a_row_first_and_then_the_list() {
    let mut w = opened("b1");
    press(&mut w, "conversation-chip");
    press(&mut w, "talk-more-c-b1-plums");
    assert!(w.rt.state().acting.is_some());
    assert!(key(&mut w, "Escape"));
    assert_eq!(w.rt.state().acting, None, "the actions are put away");
    assert_eq!(
        w.rt.state().popover,
        Some(Popover::Conversations),
        "the list stays"
    );
    assert!(has_key(&mut w.rt, "conversations-popover"));
    assert!(key(&mut w, "Escape"));
    assert_eq!(w.rt.state().popover, None);
    assert!(!has_key(&mut w.rt, "conversations-popover"));
}

#[test]
fn a_press_outside_a_list_closes_it_and_does_nothing_else() {
    let mut w = opened("b1");
    press(&mut w, "conversation-chip");
    // On the row of another bot in the sidebar: it is under the list's catch, so it does not open.
    let other = by_key(&mut w.rt, "bot-b2");
    w.rt.press_at(other.x + other.w / 2.0, other.y + other.h / 2.0);
    w.rt.finish_rows();
    assert_eq!(w.rt.state().popover, None);
    assert!(!has_key(&mut w.rt, "conversations-popover"));
    assert_eq!(
        w.rt.state().state.open.as_ref().map(|o| o.bot.as_str()),
        Some("b1"),
        "the press did not open the other bot"
    );
    // A press on the list's own rows is not outside it.
    press(&mut w, "model-chip");
    let list = by_key(&mut w.rt, "model-popover");
    w.rt.press_at(list.x + 4.0, list.y + 4.0);
    assert_eq!(w.rt.state().popover, Some(Popover::Model));
}

#[test]
fn the_chip_that_opened_a_list_closes_it_and_another_chip_changes_it() {
    let mut w = opened("b1");
    press(&mut w, "model-chip");
    press(&mut w, "model-chip");
    assert_eq!(w.rt.state().popover, None);
    press(&mut w, "model-chip");
    press(&mut w, "conversation-chip");
    assert_eq!(w.rt.state().popover, Some(Popover::Conversations));
    assert!(!has_key(&mut w.rt, "model-popover"), "one list at a time");
}

#[test]
fn a_list_is_not_there_in_a_screen_that_has_no_chip() {
    let mut w = opened("b1");
    press(&mut w, "model-chip");
    w.rt.update(|app, _| app.go(Screen::Activity));
    w.rt.finish_rows();
    assert_eq!(w.rt.state().popover, None);
    assert!(!has_key(&mut w.rt, "model-popover"));
}

// ---- The menu of a title ----

#[test]
fn the_arrow_keys_move_through_a_menu_and_enter_picks() {
    let mut w = opened("b1");
    press(&mut w, "page-menu");
    assert_eq!(
        focused(&mut w),
        "page-menu-list:0",
        "the first item has the focus"
    );
    assert!(key(&mut w, "ArrowDown"));
    assert_eq!(focused(&mut w), "page-menu-list:1");
    assert!(key(&mut w, "Enter"));
    assert_eq!(w.rt.state().screen, Screen::Routines);
    assert!(!has_key(&mut w.rt, "page-menu-list"), "the menu closed");
}

#[test]
fn escape_closes_a_menu_and_gives_the_focus_back_to_where_it_was() {
    let mut w = opened("b1");
    let before = focused(&mut w);
    press(&mut w, "page-menu");
    assert!(key(&mut w, "Escape"));
    assert!(!has_key(&mut w.rt, "page-menu-list"));
    assert_eq!(focused(&mut w), before);
    assert_eq!(w.rt.state().screen, Screen::Chat);
    assert!(
        requests_of(&w.service, "abort").is_empty(),
        "Escape was the menu's, not a bot's stop"
    );
}

#[test]
fn the_title_says_the_page_when_it_is_not_the_first_and_has_a_chevron() {
    let mut w = opened("b1");
    let chat = node_of(&mut w.rt, "page-menu").expect("the title");
    assert_eq!(chat["label"], "Maple");
    go_page(&mut w, SETTINGS_PAGE);
    let settings = node_of(&mut w.rt, "page-menu").expect("the title");
    assert_eq!(settings["label"], "Maple Settings");
    assert!(shows(&mut w.rt, "Settings"));
}

// ---- Tooltips ----

#[test]
fn the_controls_of_the_message_box_have_the_tips_of_the_page() {
    let mut w = opened("b1");
    assert_eq!(tip(&mut w, "attach").as_deref(), Some("Attach files"));
    // Nothing to send: the button is dimmed (its tip is in the test of the tips of dimmed buttons).
    press(&mut w, "model-chip");
    assert!(key(&mut w, "Escape"));
    assert_eq!(
        tip(&mut w, "model-chip").as_deref(),
        Some("This bot uses model-one. Other bots keep their own.")
    );
    w.rt.update(|app, act| {
        app.text = "Hello".to_owned();
        act.focus(native::app::COMPOSER);
    });
    w.rt.finish_rows();
    assert_eq!(tip(&mut w, "send").as_deref(), Some("Send (Enter)"));
}

#[test]
fn a_tip_is_as_wide_as_the_page_lets_it_be_and_wraps_and_a_dimmed_button_has_one() {
    let mut w = opened("b1");
    // Nothing to send: Send is dimmed, and its tip shows all the same.
    assert!(node_of(&mut w.rt, "send").is_some_and(|n| n["disabled"] == true));
    assert_eq!(hover(&mut w, "send").as_deref(), Some("Send (Enter)"));
    // A long tip wraps within the page's `--tip-w`, in more than one line.
    let at = by_key(&mut w.rt, "model-chip");
    w.rt.pointer_move(at.x + at.w / 2.0, at.y + at.h / 2.0);
    w.rt.advance(0.8);
    let tip = node_of(&mut w.rt, "weft-tooltip").expect("the tip shows");
    let bounds = bounds_of(&tip);
    assert!(
        bounds.w <= native::tokens::TIP_W + 0.5,
        "the tip is {} wide, at most {}",
        bounds.w,
        native::tokens::TIP_W
    );
    let lines = find_texts_each(&tip);
    assert!(
        lines.len() > 1 || bounds.h > 2.0 * native::tokens::LEADING,
        "the long tip wraps: {lines:?} in {bounds:?}"
    );
}

/// The sizes of the text drawn inside the element `key`.
fn sizes_in(w: &mut World, key: &str) -> Vec<f32> {
    let at = by_key(&mut w.rt, key);
    w.rt.frame()
        .cmds
        .iter()
        .filter_map(|cmd| match cmd {
            weft_gfx::Cmd::Text { origin, layout, .. }
                if origin.x >= at.x - 0.5
                    && origin.x <= at.x + at.w
                    && origin.y >= at.y - 0.5
                    && origin.y <= at.y + at.h =>
            {
                layout.glyphs.first().map(|g| g.size)
            }
            _ => None,
        })
        .collect()
}

/// Runs what opens to its full size.
fn grown(w: &mut World) {
    for _ in 0..60 {
        w.rt.advance(1.0 / 60.0);
    }
}

#[test]
fn a_select_and_its_list_have_the_words_at_the_pages_size() {
    let mut w = opened("b1");
    press(&mut w, "model-chip");
    grown(&mut w);
    let ui = native::tokens::SIZE_UI;
    let sizes = sizes_in(&mut w, "effort");
    assert!(!sizes.is_empty(), "the select shows its words");
    assert!(sizes.iter().all(|s| (s - ui).abs() < 0.01), "{sizes:?}");
    // The select is a control high, in the field's fill, with the words from the start.
    let at = by_key(&mut w.rt, "effort");
    assert!((at.h - native::tokens::CONTROL_H).abs() < 0.01, "{at:?}");
    press(&mut w, "effort");
    grown(&mut w);
    for at in 0..3 {
        let sizes = sizes_in(&mut w, &format!("effort:list:{at}"));
        assert!(!sizes.is_empty(), "option {at} is drawn");
        assert!(sizes.iter().all(|s| (s - ui).abs() < 0.01), "{sizes:?}");
    }
}

/// The text nodes under `node`, one by one.
fn find_texts_each(node: &Value) -> Vec<String> {
    let mut said = Vec::new();
    fn walk(node: &Value, said: &mut Vec<String>) {
        if let Some(t) = node["text"].as_str() {
            said.push(t.to_owned());
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, said);
        }
    }
    walk(node, &mut said);
    said
}

#[test]
fn the_model_chip_says_what_the_bot_uses_and_its_effort_in_the_pages_words() {
    let mut w = opened("b1");
    press(&mut w, "model-chip");
    choose(&mut w, "effort", "high");
    w.service
        .wait_request(|r| r["type"] == "set_model" && r["effort"] == "high");
    native::window::settle(&mut w.rt, |a| {
        a.bot().is_some_and(|b| b.effort.as_deref() == Some("high"))
    });
    w.rt.finish_rows();
    assert_eq!(
        tip(&mut w, "model-chip").as_deref(),
        Some("This bot uses model-one, thinking high. Other bots keep their own.")
    );
}

#[test]
fn stop_says_esc_unless_a_question_waits_for_it() {
    let mut w = opened("b2");
    assert_eq!(tip(&mut w, "stop").as_deref(), Some("Stop the bot (Esc)"));
    let mut asked = opened("b3");
    asked.rt.finish_rows();
    // b3 has a question that waits, and its bot is not busy: the box has Send, and the card's
    // keys are Esc (Deny) and ⌘Enter (Allow once).
    assert_eq!(
        tip(&mut asked, "answer-q-bram-Deny").as_deref(),
        Some("Deny (Esc)")
    );
    assert_eq!(
        tip(&mut asked, "answer-q-bram-Approve").as_deref(),
        Some("Allow once (⌘Enter)")
    );
    let conversation = tip(&mut asked, "answer-q-bram-Conversation").expect("a tip");
    assert!(conversation.starts_with("Bate stops asking for "));
    assert!(conversation.contains("in this conversation only"));
    assert!(conversation.ends_with("Remove it in Settings."));
    let always = tip(&mut asked, "answer-q-bram-Always").expect("a tip");
    assert!(always.contains("The bot still asks again for anything else."));
}

#[test]
fn the_tools_under_a_message_have_the_tips_of_the_page() {
    let mut w = opened("b1");
    let tree = w.rt.tree();
    let find_key = |prefix: &str| -> String {
        fn walk(node: &Value, prefix: &str, out: &mut Option<String>) {
            if out.is_none()
                && let Some(k) = node["key"].as_str()
                && k.starts_with(prefix)
                && k[prefix.len()..].parse::<i64>().is_ok()
            {
                *out = Some(k.to_owned());
            }
            for c in node["children"].as_array().into_iter().flatten() {
                walk(c, prefix, out);
            }
        }
        let mut out = None;
        walk(&tree, prefix, &mut out);
        out.unwrap_or_else(|| panic!("a `{prefix}` button"))
    };
    let (retry, edit, fork, read) = (
        find_key("retry-"),
        find_key("edit-"),
        find_key("fork-"),
        find_key("read-"),
    );
    assert_eq!(tip(&mut w, &retry).as_deref(), Some("Retry: send it again"));
    assert_eq!(tip(&mut w, &edit).as_deref(), Some("Edit"));
    assert_eq!(
        tip(&mut w, &fork).as_deref(),
        Some("Fork: a new conversation from before this message; this one stays as it is")
    );
    assert_eq!(tip(&mut w, &read).as_deref(), Some("Read aloud"));
}

#[test]
fn the_rows_of_the_conversations_list_that_have_a_tip_in_the_page_have_it_here() {
    let mut w = opened("b1");
    press(&mut w, "conversation-chip");
    assert_eq!(
        tip(&mut w, "foot-changes").as_deref(),
        Some("What the bot changed in its folder, as a diff to comment on")
    );
    assert_eq!(
        tip(&mut w, "foot-compact").as_deref(),
        Some(
            "Have the bot go on from a summary of the older messages, to make room in what it can hold; the chat here stays whole"
        )
    );
    assert_eq!(
        tip(&mut w, "foot-export"),
        None,
        "the page has none on Export"
    );
}

#[test]
fn the_meter_says_its_numbers_and_the_pane_its_close_key() {
    let mut w = opened("b1");
    assert_eq!(
        tip(&mut w, "meter").as_deref(),
        Some(
            "Context 40% full: 109k of 272k tokens. Past 80% the bot summarises the older messages."
        )
    );
    press(&mut w, "conversation-chip");
    press(&mut w, "foot-changes");
    assert_eq!(tip(&mut w, "pane-close").as_deref(), Some("Close (Esc)"));
    assert_eq!(tip(&mut w, "pane-head").as_deref(), None);
}

#[test]
fn a_tip_shows_after_the_pointer_has_rested_and_goes_with_it() {
    let mut w = opened("b1");
    assert_eq!(
        hover(&mut w, "attach").as_deref(),
        Some("Attach files"),
        "the words of the page"
    );
    // A press on the button puts the tip away until the pointer has left and come back.
    let at = by_key(&mut w.rt, "meter");
    w.rt.pointer_move(at.x + at.w / 2.0, at.y + at.h / 2.0);
    w.rt.advance(0.8);
    assert!(w.rt.tooltip_shown());
    w.rt.press_at(at.x + at.w / 2.0, at.y + at.h / 2.0);
    assert!(!w.rt.tooltip_shown(), "a press hides it");
}
