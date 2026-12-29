//! What an independent review found: each thing a person would be told wrong, or not told.
#![cfg(feature = "gui")]

mod bot_settings_world;
mod support;

use native::app::{App, Screen, picture_now};
use native::bridge::Bridge;
use native::fixture::{Data, Fixture};
use native::window::{rest, runtime, settle};
use native::zone::Zone;
use serde_json::{Value, json};
use support::*;
use weft::{KeyEvent, Runtime, Scheme};
use weft_gfx::Cmd;

fn open_at(data: Data, bot: &'static str, size: (f32, f32)) -> (Fixture, Runtime<App>) {
    let service = Fixture::start(data);
    let bridge = Bridge::start(service.socket().to_path_buf());
    let app = App::new(bridge, Zone::Fixed(0), Some(picture_now()), None);
    let mut rt = runtime(app, size, 1.0, false);
    settle(&mut rt, |a| a.connected() && !a.state.bots.is_empty());
    rt.update(|app, _| app.open(bot));
    settle(&mut rt, move |a| {
        a.state.loaded && a.state.open.as_ref().is_some_and(|o| o.bot == bot) && a.state.idle()
    });
    rest(&mut rt);
    (service, rt)
}

fn open(data: Data, bot: &'static str) -> (Fixture, Runtime<App>) {
    open_at(data, bot, (1000.0, 700.0))
}

/// Every node's words under `key` (`"text"`, `"label"`), a line each.
fn lines(rt: &mut Runtime<App>, keys: &[&str]) -> String {
    fn walk(node: &Value, keys: &[&str], out: &mut String) {
        for key in keys {
            if let Some(words) = node[*key].as_str() {
                out.push_str(words);
                out.push('\n');
            }
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, keys, out);
        }
    }
    let mut out = String::new();
    walk(&rt.tree(), keys, &mut out);
    out
}

fn said(rt: &mut Runtime<App>) -> String {
    lines(rt, &["text", "label", "value"])
}

/// b3 (Bram) asks a question in the made-up data; `entries` is its conversation, one row a
/// second apart.
fn transcript(bot: &str, entries: Vec<Value>) -> Data {
    let mut data = Data::sample();
    let count = entries.len() as i64;
    let rows = entries
        .into_iter()
        .zip(1..)
        .map(|(e, seq)| {
            json!({"seq": seq, "at": picture_now() - (count - seq + 1) * 1_000, "entry": e})
        })
        .collect();
    data.transcripts.insert(bot.into(), rows);
    data
}

fn prompt() -> Value {
    json!({"type": "prompt", "nonce": "a", "text": "Do it."})
}

fn begin() -> Value {
    json!({"type": "turn_start", "nonce": "a"})
}

fn end(reason: &str) -> Value {
    json!({"type": "turn_end", "reason": reason})
}

fn start(tool: &str, args: Value) -> Value {
    json!({"type": "tool_start", "call": "c", "tool": tool, "args": args})
}

fn done(error: bool) -> Value {
    json!({"type": "tool_end", "call": "c", "output": "out", "isError": error})
}

fn one_finished(tool: &str, args: Value) -> String {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            start(tool, args),
            done(false),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    said(&mut rt)
}

#[test]
fn an_installed_agent_with_a_question_open_is_not_said_to_deny_it() {
    let mut data = Data::sample();
    let bot = data.bots.iter_mut().find(|b| b["id"] == "b3").expect("b3");
    bot["agent"] = json!(["scout", "acp"]);
    bot["busy"] = json!(true);
    let (_service, mut rt) = open(data, "b3");
    assert_eq!(placeholder(&mut rt), "Enter queues it for later");
}

#[test]
fn each_kind_of_call_has_a_verb_that_is_true_of_it() {
    for (tool, args, words) in [
        (
            "search",
            json!({"pattern": "TODO", "path": "src"}),
            "Searched for TODO in src",
        ),
        (
            "browser",
            json!({"action": "open", "url": "https://plums.example"}),
            "Opened https://plums.example",
        ),
        ("browser", json!({"action": "look"}), "Looked at the page"),
        (
            "browser",
            json!({"action": "click", "element": 4}),
            "Clicked in the page",
        ),
        (
            "mail",
            json!({"action": "search", "query": "plums"}),
            "Searched Mail for plums",
        ),
        (
            "calendar",
            json!({"action": "create", "title": "Picking"}),
            "Created an event: Picking",
        ),
        ("github__list_issues", json!({}), "Used github: list_issues"),
        (
            "web_fetch",
            json!({"url": "https://plums.example"}),
            "Opened https://plums.example",
        ),
    ] {
        let words_said = one_finished(tool, args);
        assert!(words_said.contains(words), "{tool}: {words_said}");
        assert!(!words_said.contains("Made "), "{tool}: {words_said}");
    }
}

#[test]
fn a_refused_call_is_not_named_as_done_however_long_its_command_is() {
    let long = format!("git push origin main --{}", "x".repeat(400));
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            start("run", json!({"command": long})),
            done(true),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let words = said(&mut rt);
    assert!(
        words.contains("Failed: run git push origin main"),
        "{words}"
    );
    assert!(!words.contains("Ran git push"), "{words}");
    let names = lines(&mut rt, &["label"]);
    assert!(names.contains("Failed: run git push"), "{names}");
    // The row ends inside the column, so the sign after the words is in sight.
    let tree = rt.tree();
    let row = bounds_of(
        find(&tree, &|n| {
            n["label"]
                .as_str()
                .is_some_and(|l| l.starts_with("Failed: "))
        })
        .expect("the row"),
    );
    let band = find(&tree, &|n| {
        n["key"].as_str().is_some_and(|k| k.starts_with("said-"))
    })
    .map(bounds_of)
    .expect("the person's message, as wide as the column");
    assert!(
        row.x + row.w <= band.x + band.w + 0.5,
        "{row:?} runs past the column, {band:?}"
    );
}

#[test]
fn a_call_that_waits_for_the_person_is_said_to_wait() {
    let data = transcript(
        "b3",
        vec![
            prompt(),
            begin(),
            start("run", json!({"command": "git push"})),
        ],
    );
    let (_service, mut rt) = open(data, "b3");
    let words = said(&mut rt);
    assert!(words.contains("Waiting for you: run git push"), "{words}");
    assert!(!words.contains("Running git push"), "{words}");
}

#[test]
fn a_call_that_never_came_back_is_not_ticked_as_done() {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            start("run", json!({"command": "sleep 9"})),
            end("aborted"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let words = said(&mut rt);
    assert!(words.contains("Not finished: run sleep 9"), "{words}");
    assert!(!words.contains("Ran sleep 9"), "{words}");
}

#[test]
fn a_run_of_several_calls_counts_the_failed_one_apart_and_first() {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            start("run", json!({"command": "ls"})),
            done(false),
            json!({"type": "tool_start", "call": "d", "tool": "run", "args": {"command": "nope"}}),
            json!({"type": "tool_end", "call": "d", "output": "no", "isError": true}),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let words = said(&mut rt);
    assert!(words.contains("1 failed, ran 1 command"), "{words}");
    assert!(!words.contains("Ran 2 commands"), "{words}");
}

#[test]
fn a_screen_reader_hears_who_is_speaking() {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            json!({"type": "text", "delta": "Done."}),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let tree = rt.tree();
    for name in ["You", "Sedge"] {
        assert!(
            find(&tree, &|n| n["role"] == "group" && n["label"] == name).is_some(),
            "no group called {name}"
        );
    }
}

#[test]
fn a_turn_that_only_answered_says_how_long_it_took() {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            json!({"type": "text", "delta": "Done."}),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let words = said(&mut rt);
    assert!(words.contains("Took "), "{words}");
}

#[test]
fn a_file_written_twice_is_counted_once() {
    let write = |call: &str, tool: &str| {
        [
            json!({"type": "tool_start", "call": call, "tool": tool, "args": {"path": "notes/a.md"}}),
            json!({"type": "tool_end", "call": call, "output": "ok", "isError": false}),
        ]
    };
    let mut entries = vec![prompt(), begin()];
    entries.extend(write("x", "write"));
    entries.extend(write("y", "edit"));
    entries.push(end("done"));
    let (_service, mut rt) = open(transcript("b6", entries), "b6");
    let words = said(&mut rt);
    assert!(words.contains("Changed 1 file"), "{words}");
}

#[test]
fn characters_that_reorder_are_named_in_a_shut_row_and_a_long_line_is_cut() {
    let command = format!("cat \u{202E}txt.sh {}", "y".repeat(600));
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            start("run", json!({"command": command})),
            done(false),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let words = said(&mut rt);
    assert!(!words.contains('\u{202E}'), "{words}");
    let longest = words.lines().map(|l| l.chars().count()).max().unwrap_or(0);
    assert!(longest < 260, "{longest}");
}

#[test]
fn after_a_stopped_turn_the_newest_replys_actions_are_still_in_sight() {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            json!({"type": "text", "delta": "Half of an answer."}),
            end("aborted"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let reply = by_text(&mut rt, "Half of an answer.");
    let tree = rt.tree();
    let copy = find(&tree, &|n| n["label"] == "Copy the reply").expect("copy");
    assert!(
        bounds_of(copy).y >= reply.y + reply.h - 0.5,
        "the actions lie over the reply, to be shown on hover"
    );
}

/// Tab until a `"text"` somewhere says `words`.
fn tab_until(rt: &mut Runtime<App>, words: &str) -> bool {
    for _ in 0..120 {
        rt.key_down(&KeyEvent::new("Tab"));
        rest(rt);
        if lines(rt, &["text"]).contains(words) {
            return true;
        }
    }
    false
}

#[test]
fn the_keyboard_reaches_the_whole_path_of_an_attached_file() {
    let data = transcript(
        "b6",
        vec![
            json!({"type": "prompt", "nonce": "a", "text": "Read it.\n\nAttached:\n- attachments/9f2c/plan.pdf"}),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    assert!(tab_until(&mut rt, "attachments/9f2c/plan.pdf"));
}

#[test]
fn an_attached_list_of_another_shape_stays_words() {
    let data = transcript(
        "b6",
        vec![
            json!({"type": "prompt", "nonce": "a", "text": "Read it.\n\nAttached:\n- my notes, on the desk"}),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let words = said(&mut rt);
    assert!(words.contains("- my notes, on the desk"), "{words}");
    assert!(!words.contains("Attached file"), "{words}");
}

#[test]
fn the_context_ring_is_wefts_and_says_its_share_to_the_keyboard() {
    let (_service, mut rt) = open(Data::sample(), "b1");
    let tree = rt.tree();
    let meter = find(&tree, &|n| {
        n["label"]
            .as_str()
            .is_some_and(|l| l.starts_with("Context 40% full"))
    })
    .expect("the meter");
    assert!(
        find(meter, &|n| n["role"] == "progressbar").is_some(),
        "the ring is not weft's"
    );
    assert!(tab_until(&mut rt, "Context 40% full"));
}

#[test]
fn title_tabs_and_messages_start_on_one_edge_where_they_are_over_one_another() {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            json!({"type": "text", "delta": "Here it is."}),
            end("done"),
        ],
    );
    let (_service, mut rt) = open_at(data, "b6", (1000.0, 800.0));
    let title = by_key(&mut rt, native::pages::TITLE);
    let tab = by_text(&mut rt, "Chat");
    let reply = by_text(&mut rt, "Here it is.");
    close(title.x, reply.x, "the title and the reply");
    close(
        tab.x + native::tokens::SPACE_3,
        reply.x,
        "the first tab's word and the reply",
    );
}

#[test]
fn a_failed_turn_reads_as_a_failure() {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            json!({"type": "turn_end", "reason": "error", "error": "The model could not be reached: connection refused (127.0.0.1:11434). Check that the model server is running."}),
        ],
    );
    let (_service, mut rt) = open_at(data, "b6", (1280.0, 800.0));
    let tree = rt.tree();
    let words = bounds_of(
        find(&tree, &|n| {
            n["text"]
                .as_str()
                .is_some_and(|t| t.starts_with("The reply failed"))
        })
        .expect("why it failed"),
    );
    let retry = by_key(&mut rt, "retry-turn");
    assert!(
        retry.x - (words.x + words.w) < 24.0,
        "Retry is beside the words: {words:?} {retry:?}"
    );
    assert!(words.w < 560.0, "{words:?}");
    let ink = native::tokens::Tokens::of(Scheme::Light).fg;
    let colours: Vec<_> = rt
        .frame()
        .cmds
        .iter()
        .filter_map(|c| match c {
            Cmd::Text { origin, colors, .. }
                if (words.x - 0.5..words.x + words.w).contains(&origin.x)
                    && (words.y - 0.5..words.y + words.h).contains(&origin.y) =>
            {
                Some(colors.to_vec())
            }
            _ => None,
        })
        .collect();
    assert!(
        colours.iter().all(|c| c.iter().all(|c| *c == ink)),
        "the words are in the normal colour: {colours:?}"
    );
}

#[test]
fn an_opened_run_has_no_border_and_cuts_no_line() {
    let long: String = (1..30).map(|i| format!("row {i:02}\n")).collect();
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            start("run", json!({"command": "ls"})),
            json!({"type": "tool_end", "call": "c", "output": long, "isError": false}),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    rt.update(|app, _| {
        let id = app.shown.iter().find_map(|s| match s {
            native::chat::Shown::Run { id, .. } => Some(*id),
            _ => None,
        });
        app.runs.insert(id.expect("a run"), true);
    });
    rest(&mut rt);
    let output =
        bounds_of(find(&rt.tree(), &|n| n["label"] == "Output").expect("the output is shown"));
    let around = rt
        .frame()
        .cmds
        .iter()
        .filter(|c| {
            matches!(c, Cmd::Border { rect, colors, .. }
                if colors.top.a > 0.0
                    && rect.y <= output.y + 0.5
                    && rect.y + rect.h >= output.y + output.h - 0.5
                    && rect.x <= output.x + 0.5
                    && rect.x + rect.w >= output.x + output.w - 0.5)
        })
        .count();
    assert_eq!(around, 0, "boxes round the output");
    let body = find(&rt.tree(), &|n| {
        n["key"]
            .as_str()
            .is_some_and(|k| k.ends_with(":output:body"))
    })
    .map(bounds_of)
    .expect("the body of the output");
    // The last line that shows ends where the held height does.
    let lines: Vec<_> = keyed(&rt.tree(), ":output:line:");
    let held = body.y + body.h;
    assert!(
        lines
            .iter()
            .all(|l| l.y + l.h <= held + 0.5 || l.y >= held - 0.5),
        "a line is cut through: held to {held}, {:?}",
        lines.iter().find(|l| l.y < held && l.y + l.h > held)
    );
    assert!(lines.len() > 8, "{}", lines.len());
    assert!(said(&mut rt).contains("Show all"), "the rest can be had");
}

fn routine_dialog(size: (f32, f32)) -> (Fixture, Runtime<App>) {
    let (service, mut rt) = open_at(Data::sample(), "b1", size);
    service.answer("list_routines", json!({"routines": []}));
    rt.update(|app, _| app.go(Screen::Routines));
    rest(&mut rt);
    settle(&mut rt, |a| a.state.idle());
    rest(&mut rt);
    assert!(rt.focus("routines-new") && rt.key_down(&KeyEvent::new("Enter")));
    rest(&mut rt);
    settle(&mut rt, |a| a.state.idle());
    rest(&mut rt);
    (service, rt)
}

#[test]
fn a_long_dialog_in_a_low_window_scrolls_says_so_and_keeps_its_buttons() {
    let (_service, mut rt) = routine_dialog((620.0, 500.0));
    let panel = by_key(&mut rt, "routines-dialog");
    let go = by_key(&mut rt, "routines-go");
    assert!(
        panel.y >= 0.0 && panel.y + panel.h <= 500.0,
        "the dialog is inside the window: {panel:?}"
    );
    assert!(go.y + go.h <= panel.y + panel.h, "the buttons are in it");
    assert!(has_key(&mut rt, "routines-dialog-rule"));
    assert!(said(&mut rt).contains("More below"));
    rt.scroll_by("routines-dialog-body", 0.0, 4000.0);
    rest(&mut rt);
    assert!(
        !said(&mut rt).contains("More below"),
        "nothing more below at the end"
    );
}

#[test]
fn a_short_dialog_has_no_line_over_its_buttons() {
    let mut w = bot_settings_world::settings("b1");
    press(&mut w, "bot:b1:delete");
    assert!(said(&mut w.rt).contains("Delete this bot?"));
    assert!(!has_key(&mut w.rt, "bot:b1:confirm-rule"));
}

/// Opens the dialog `panel` with the keyboard on `opener`, and shuts it twice: with Esc and by a
/// press outside it. Each time the keyboard is back on what opened it.
fn shuts_both_ways(rt: &mut Runtime<App>, opener: &str, panel: &str) {
    for by_key_press in [true, false] {
        assert!(rt.focus(opener), "{opener} is there");
        assert!(rt.key_down(&KeyEvent::new("Enter")));
        rest(rt);
        settle(rt, |a| a.state.idle());
        rest(rt);
        assert!(has_key(rt, &format!("{panel}:title")), "{panel} opened");
        if by_key_press {
            assert!(rt.key_down(&KeyEvent::new("Escape")));
        } else {
            rt.pointer_down(4.0, 4.0);
            rt.pointer_up(4.0, 4.0);
        }
        rest(rt);
        rt.advance(1.0);
        assert!(!has_key(rt, &format!("{panel}:title")), "{panel} shut");
        assert_eq!(
            rt.focused().as_ref().map(|k| k.as_str()),
            Some(opener),
            "{panel}: the keyboard is back"
        );
    }
}

#[test]
fn the_question_before_a_delete_shuts_both_ways() {
    let mut w = bot_settings_world::settings("b1");
    shuts_both_ways(&mut w.rt, "bot:b1:delete", "bot:b1:confirm");
}

#[test]
fn the_project_dialog_shuts_both_ways() {
    let (_service, mut rt) = open(Data::sample(), "b1");
    rt.update(|app, _| app.go(native::app::Screen::Projects));
    rest(&mut rt);
    shuts_both_ways(&mut rt, native::projects::NEW, "project-dialog");
}

#[test]
fn what_the_plus_of_the_sidebar_opens_gives_the_keyboard_back_to_it() {
    let (_service, mut rt) = open(Data::sample(), "b1");
    for item in ["new-menu:1", "new-menu:2"] {
        assert!(rt.focus("new"));
        assert!(rt.key_down(&KeyEvent::new("Enter")));
        rest(&mut rt);
        press_key(&mut rt, item);
        rest(&mut rt);
        assert_ne!(rt.focused().as_ref().map(|k| k.as_str()), Some("new"));
        assert!(rt.key_down(&KeyEvent::new("Escape")));
        rest(&mut rt);
        rt.advance(1.0);
        assert_eq!(
            rt.focused().as_ref().map(|k| k.as_str()),
            Some("new"),
            "{item}"
        );
    }
}

#[test]
fn the_routine_dialog_shuts_both_ways() {
    let (service, mut rt) = open(Data::sample(), "b1");
    service.answer("list_routines", json!({"routines": []}));
    rt.update(|app, _| app.go(Screen::Routines));
    rest(&mut rt);
    settle(&mut rt, |a| a.state.idle());
    rest(&mut rt);
    shuts_both_ways(&mut rt, "routines-new", "routines-dialog");
}

#[test]
fn the_sheet_of_a_new_connector_shuts_both_ways() {
    let (_service, mut rt) = open(Data::sample(), "b1");
    press_key(&mut rt, "addons");
    shuts_both_ways(&mut rt, "connectors-new", "sheet-panel");
}

fn press_key(rt: &mut Runtime<App>, key: &str) {
    assert!(rt.press_key(key), "{key} is there");
    rest(rt);
    settle(rt, |a| a.state.idle());
    rest(rt);
}

#[test]
fn the_question_before_an_import_shuts_both_ways() {
    let (_service, mut rt) = open(Data::sample(), "b1");
    rt.update(|app, _| app.go(Screen::NewBot));
    rest(&mut rt);
    for by_key_press in [true, false] {
        assert!(rt.focus("newbot-choose"));
        assert!(rt.key_down(&KeyEvent::new("Enter")));
        assert!(rt.answer_panel(vec!["/tmp/pip.bate-bot".into()]));
        rest(&mut rt);
        settle(&mut rt, |a| a.state.idle());
        rest(&mut rt);
        assert!(has_key(&mut rt, "newbot-import-panel:title"));
        if by_key_press {
            assert!(rt.key_down(&KeyEvent::new("Escape")));
        } else {
            rt.pointer_down(4.0, 4.0);
            rt.pointer_up(4.0, 4.0);
        }
        rest(&mut rt);
        rt.advance(1.0);
        assert!(!has_key(&mut rt, "newbot-import-panel:title"), "shut");
        assert_eq!(
            rt.focused().as_ref().map(|k| k.as_str()),
            Some("newbot-choose"),
            "the keyboard is back"
        );
    }
}

/// The bounds of every node whose key holds `part`.
fn keyed(node: &Value, part: &str) -> Vec<Bounds> {
    let mut out: Vec<_> = node["children"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|child| keyed(child, part))
        .collect();
    if node["key"].as_str().is_some_and(|k| k.contains(part)) {
        out.push(bounds_of(node));
    }
    out
}

// The second review.

/// One finished call, as the CLI adapter (`agentcore/src/cli.rs`) or the ACP adapter
/// (`acp.rs`) of an installed agent reports it, then the run opened.
fn shut_and_open(tool: &str, args: Value) -> (String, String) {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            start(tool, args),
            done(false),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let shut = said(&mut rt);
    open_runs(&mut rt);
    (shut, said(&mut rt))
}

fn open_runs(rt: &mut Runtime<App>) {
    rt.update(|app, _| {
        let ids: Vec<_> = app
            .shown
            .iter()
            .filter_map(|s| match s {
                native::chat::Shown::Run { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        for id in ids {
            app.runs.insert(id, true);
        }
    });
    rest(rt);
}

#[track_caller]
fn each_says(shapes: &[(&str, Value, &str)]) {
    for (tool, args, words) in shapes {
        let (shut, _) = shut_and_open(tool, args.clone());
        assert!(shut.lines().any(|l| l == *words), "{tool} {args}: {shut}");
    }
}

#[test]
fn the_file_changes_of_codex_name_their_files() {
    // `file_change`: tool `edit`, the changed files in `changes`.
    each_says(&[
        (
            "edit",
            json!({"changes": [{"path": "src/a.rs", "kind": "update"}]}),
            "Edited src/a.rs",
        ),
        (
            "edit",
            json!({"changes": [{"path": "src/a.rs", "kind": "update"}, {"path": "src/b.rs", "kind": "add"}]}),
            "Edited src/a.rs and 1 more",
        ),
    ]);
}

#[test]
fn the_capitalised_tools_of_the_claude_cli_are_said_as_bates_own() {
    // `tool_use`: the CLI's own name and input.
    each_says(&[
        ("Read", json!({"file_path": "a.md"}), "Read a.md"),
        (
            "Write",
            json!({"file_path": "a.md", "content": "x"}),
            "Wrote a.md",
        ),
        (
            "Edit",
            json!({"file_path": "a.md", "old_string": "x", "new_string": "y"}),
            "Edited a.md",
        ),
        ("Bash", json!({"command": "ls -la"}), "Ran ls -la"),
        (
            "Grep",
            json!({"pattern": "TODO", "path": "src"}),
            "Searched for TODO in src",
        ),
    ]);
}

#[test]
fn the_tools_of_bates_bridge_are_said_under_their_own_names() {
    // Claude CLI names a server's tool `mcp__<server>__<tool>`.
    each_says(&[
        (
            "mcp__bate__browser",
            json!({"action": "look"}),
            "Looked at the page",
        ),
        (
            "mcp__bate__apple",
            json!({"tool": "mail", "args": {"action": "search", "query": "plums"}}),
            "Searched Mail for plums",
        ),
        ("mcp__bate__list_peers", json!({}), "Used list_peers"),
        (
            "mcp__github__list_issues",
            json!({}),
            "Used github: list_issues",
        ),
    ]);
}

#[test]
fn the_file_tools_of_opencode_name_their_files() {
    // `tool_use`: the tool's name and its `state.input`.
    each_says(&[
        ("read", json!({"filePath": "a.md"}), "Read a.md"),
        ("edit", json!({"filePath": "a.md"}), "Edited a.md"),
        ("bash", json!({"command": "ls"}), "Ran ls"),
    ]);
}

#[test]
fn a_call_of_an_acp_agent_with_no_target_is_counted() {
    // The tool is the ACP kind; the arguments are `title`, `rawInput` and `locations`.
    for (tool, args, words, line) in [
        ("read", json!({}), "Read 1 file", "Read a file"),
        (
            "edit",
            json!({"rawInput": {}}),
            "Edited 1 file",
            "Edited a file",
        ),
        ("execute", json!({}), "Ran 1 command", "Ran a command"),
        (
            "edit",
            json!({"title": "Edit the notes"}),
            "Edited 1 file",
            "Edit the notes",
        ),
    ] {
        let (shut, opened) = shut_and_open(tool, args.clone());
        assert!(shut.lines().any(|l| l == words), "{tool} {args}: {shut}");
        assert!(opened.lines().any(|l| l == line), "{tool} {args}: {opened}");
    }
    each_says(&[(
        "edit",
        json!({"title": "Edit", "locations": [{"path": "a.md"}]}),
        "Edited a.md",
    )]);
}

#[test]
fn a_call_that_still_runs_is_not_said_to_be_unfinished() {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            start("run", json!({"command": "sleep 9"})),
            json!({"type": "steered", "text": "And the pears."}),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let words = said(&mut rt);
    assert!(words.contains("Running sleep 9"), "{words}");
    assert!(!words.contains("Not finished"), "{words}");
}

#[test]
fn send_is_said_to_deny_only_when_it_does() {
    let mut data = Data::sample();
    let bot = data.bots.iter_mut().find(|b| b["id"] == "b3").expect("b3");
    bot["agent"] = json!(["scout", "acp"]);
    bot["busy"] = json!(true);
    let (_service, mut rt) = open(data, "b3");
    rt.focus("composer");
    rt.type_text("Also the pears.");
    rest(&mut rt);
    let words = said(&mut rt);
    assert!(words.contains("Queue message"), "{words}");
    assert!(!words.contains("Send instead"), "{words}");
}

#[test]
fn another_conversation_starts_with_every_detail_held() {
    let (_service, mut rt) = open(Data::sample(), "b1");
    rt.update(|app, _| {
        app.unfolded.insert("call-4:output".into());
        app.open("b6");
    });
    rest(&mut rt);
    let mut held = true;
    rt.update(|app, _| held = app.unfolded.is_empty());
    assert!(held);
}

/// The tints of the signs drawn inside `area`, and where each starts.
fn signs(rt: &mut Runtime<App>, area: Bounds) -> Vec<(f32, Option<weft::Color>)> {
    rt.frame()
        .cmds
        .iter()
        .filter_map(|c| match c {
            Cmd::Image { rect, tint, .. }
                if rect.x >= area.x - 0.5
                    && rect.x + rect.w <= area.x + area.w + 0.5
                    && rect.y >= area.y - 0.5
                    && rect.y + rect.h <= area.y + area.h + 0.5 =>
            {
                Some((rect.x, *tint))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_failed_call_has_one_sign_in_the_colour_of_failure_beside_its_words() {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            start("run", json!({"command": "nope"})),
            done(true),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    let tree = rt.tree();
    let row = bounds_of(find(&tree, &|n| n["label"] == "Failed: run nope").expect("the row"));
    let words = by_text(&mut rt, "Failed: run nope");
    let drawn = signs(&mut rt, row);
    let danger = native::tokens::Tokens::of(Scheme::Light).danger;
    // The chevron that opens the row, then the sign of failure, then the words.
    assert_eq!(drawn.len(), 2, "{drawn:?}");
    assert_eq!(drawn[1].1, Some(danger), "{drawn:?}");
    assert!(drawn[1].0 < words.x, "{drawn:?} {words:?}");
}

#[test]
fn the_way_to_the_latest_message_covers_nothing_that_is_read() {
    let long: String = (1..80)
        .map(|i| format!("Line {i} of the reply.\n\n"))
        .collect();
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            json!({"type": "text", "delta": long}),
            end("done"),
        ],
    );
    let (_service, mut rt) = open(data, "b6");
    assert!(rt.scroll_by(native::app::LOG, 0.0, -900.0));
    rest(&mut rt);
    let jump = by_key(&mut rt, native::talk::JUMP);
    let log = by_key(&mut rt, native::app::LOG);
    assert!(
        jump.y >= log.y + log.h - 0.5,
        "the button lies on the log: {jump:?} {log:?}"
    );
    let words = by_key(&mut rt, "composer");
    assert!(
        jump.y >= words.y + words.h - 0.5,
        "nor on the message box's words"
    );
}

#[test]
fn in_a_narrow_window_the_title_starts_where_the_messages_do() {
    let data = transcript(
        "b6",
        vec![
            prompt(),
            begin(),
            json!({"type": "text", "delta": "Here it is."}),
            end("done"),
        ],
    );
    let (_service, mut rt) = open_at(data, "b6", (620.0, 700.0));
    let title = by_key(&mut rt, native::pages::TITLE);
    let reply = by_text(&mut rt, "Here it is.");
    close(title.x, reply.x, "the title and the reply");
    let toggle = by_key(&mut rt, "nav-toggle");
    assert!(toggle.x + toggle.w <= 620.0 && toggle.x > title.x + title.w);
}

/// Whether anything drawn over the middle of `area`, no larger than it, is faded.
fn faded(rt: &mut Runtime<App>, area: Bounds) -> bool {
    let (x, y) = (area.x + area.w / 2.0, area.y + area.h / 2.0);
    rt.frame().cmds.iter().any(|c| match c {
        Cmd::PushLayer(layer) => {
            let b = layer.bounds;
            layer.opacity > 0.0
                && layer.opacity < 1.0
                && (b.x..b.x + b.w).contains(&x)
                && (b.y..b.y + b.h).contains(&y)
                && b.w <= area.w + 8.0
                && b.h <= area.h + 8.0
        }
        _ => false,
    })
}

#[test]
fn a_button_that_cannot_be_pressed_yet_is_not_faded() {
    let (_service, mut rt) = open(Data::sample(), "b1");
    let send = by_key(&mut rt, "send");
    assert!(!faded(&mut rt, send), "Send");
    press_key(&mut rt, "new");
    press_key(&mut rt, "new-menu:1");
    let add = by_key(&mut rt, "dialog-add-name");
    assert!(!faded(&mut rt, add), "Add");
}

#[test]
fn before_the_context_is_known_its_control_shows_an_empty_ring() {
    let (_service, mut rt) = open(Data::sample(), "b5");
    let button = by_key(&mut rt, "context-button");
    assert!(signs(&mut rt, button).is_empty(), "a sign, not a ring");
    let ring = rt.frame().cmds.iter().any(|c| {
        matches!(c, Cmd::Border { rect, radii, colors, .. }
            if rect.w == native::tokens::ICON
                // In the colour of a line that is to be seen (3:1), not of a divider.
                && colors.top == native::tokens::Tokens::of(Scheme::Light).border_field
                && rect.h == rect.w
                && radii.tl >= rect.w / 2.0
                && (button.x..button.x + button.w).contains(&rect.x))
    });
    assert!(ring);
}

/// The colour of the words in `area`.
fn words_color(rt: &mut Runtime<App>, area: Bounds) -> Option<weft::Color> {
    rt.frame().cmds.iter().find_map(|c| match c {
        Cmd::Text { origin, colors, .. }
            if origin.x >= area.x
                && origin.x <= area.x + area.w
                && origin.y >= area.y
                && origin.y <= area.y + area.h =>
        {
            colors.first().copied()
        }
        _ => None,
    })
}

#[test]
fn a_button_that_cannot_be_pressed_yet_is_told_apart_from_one_that_can() {
    let (_service, mut rt) = open(Data::sample(), "b1");
    press_key(&mut rt, "new");
    press_key(&mut rt, "new-menu:1");
    // Only words in sight are drawn.
    rt.update(|_, act| act.scroll_into_view("dialog-add-name"));
    native::window::rest(&mut rt);
    let add = by_key(&mut rt, "dialog-add-name");
    let cancel = by_key(&mut rt, native::projects::CANCEL);
    let k = native::tokens::Tokens::of(weft::Scheme::Light);
    assert_eq!(words_color(&mut rt, add), Some(k.fg_muted), "it waits");
    assert_eq!(words_color(&mut rt, cancel), Some(k.fg), "it can");
}

#[test]
fn every_file_of_two_codex_calls_is_counted() {
    let change = |call: &str, paths: &[&str]| {
        let changes: Vec<Value> = paths
            .iter()
            .map(|p| json!({"path": p, "kind": "update"}))
            .collect();
        [
            json!({"type": "tool_start", "call": call, "tool": "edit", "args": {"changes": changes}}),
            json!({"type": "tool_end", "call": call, "output": "ok", "isError": false}),
        ]
    };
    let mut entries = vec![prompt(), begin()];
    entries.extend(change("x", &["src/a.rs", "src/b.rs"]));
    entries.extend(change("y", &["src/c.rs"]));
    entries.push(end("done"));
    let (_service, mut rt) = open(transcript("b6", entries), "b6");
    let words = said(&mut rt);
    assert!(words.contains("Changed 3 files"), "{words}");
}

#[test]
fn one_codex_change_to_several_files_keeps_its_count() {
    let words = one_finished(
        "edit",
        json!({"changes": [{"path": "src/a.rs", "kind": "update"}, {"path": "src/b.rs", "kind": "add"}]}),
    );
    assert!(words.contains("Changed 2 files"), "{words}");
}

#[test]
fn argument_shapes_that_name_no_file_are_ignored_and_the_call_counted() {
    for args in [
        json!({"changes": "src/a.rs"}),
        json!({"changes": [{"kind": "update"}, {"path": ""}, {"path": 4}]}),
        json!({"path": ""}),
        json!({"path": 4}),
    ] {
        let (shut, opened) = shut_and_open("edit", args.clone());
        assert!(shut.lines().any(|l| l == "Edited 1 file"), "{args}: {shut}");
        assert!(
            opened.lines().any(|l| l == "Edited a file"),
            "{args}: {opened}"
        );
    }
}

#[test]
fn only_the_apple_apps_are_named_by_what_the_apple_tool_was_asked() {
    let (shut, opened) = shut_and_open(
        "mcp__bate__apple",
        json!({"tool": "run", "args": {"command": "rm -rf /"}}),
    );
    assert!(
        !shut.contains("rm -rf") && !opened.contains("Ran rm"),
        "{shut}{opened}"
    );
}

#[test]
fn a_command_of_an_acp_agent_with_only_a_title_says_it() {
    let (shut, _) = shut_and_open("execute", json!({"title": "List the orchard"}));
    assert!(shut.lines().any(|l| l == "List the orchard"), "{shut}");
}
