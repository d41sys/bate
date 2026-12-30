//! Pinned live-action status strip shown directly above the composer while a bot is actively
//! executing tool steps in the open conversation.
//!
//! Renders only when the active turn has at least one non-plan tool call, keeping idle turns and
//! text-only waiting states uncluttered.

use crate::chat::{self, Call, Item, Json};

/// Maximum characters shown for the target part of a live action summary before truncating.
const MAX_TARGET_CHARS: usize = 48;

/// Snapshot of the bot's live tool execution in the current turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveStatus {
    /// Human-readable action and target (e.g. `Browser · example.com`, `Running command · cargo test`).
    pub summary: String,
    /// 1-based count of tool steps started in the active turn.
    pub step: usize,
    /// Whether the highlighted tool call is still in flight (`output.is_none()`).
    pub active: bool,
}

/// Extracts the active turn's live tool status from `items`, or `None` when idle or when the
/// current turn has not started any tool call yet.
pub fn extract(running: bool, items: &[Item]) -> Option<LiveStatus> {
    if !running {
        return None;
    }
    let turn = items
        .iter()
        .rposition(|item| matches!(item, Item::User(_)))
        .map_or(items, |at| &items[at + 1..]);
    if turn.iter().any(|item| matches!(item, Item::Ended { .. })) {
        return None;
    }
    let tools: Vec<&Call> = turn
        .iter()
        .filter_map(|item| match item {
            Item::Tool(call) if call.tool != "plan" => Some(call),
            _ => None,
        })
        .collect();
    if tools.is_empty() {
        return None;
    }
    // What a helper does is on its own line.
    let own = || (tools.iter().rev().copied()).filter(|call| !chat::is_helpers_call(call));
    let current = own()
        .find(|call| call.output.is_none())
        .or_else(|| own().next())?;
    Some(LiveStatus {
        summary: format_action(current),
        step: tools.len(),
        active: current.output.is_none(),
    })
}

fn first_str<'a>(values: impl IntoIterator<Item = Option<&'a Json>>) -> Option<&'a str> {
    values
        .into_iter()
        .flatten()
        .find_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
}

/// Normalizes whitespace and truncates `raw` cleanly to `MAX_TARGET_CHARS` characters.
fn truncate_target(raw: &str) -> String {
    let mut normalized = String::new();
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            normalized.push(ch);
            prev_space = false;
        }
    }
    match normalized.char_indices().nth(MAX_TARGET_CHARS) {
        Some((at, _)) => format!("{}…", normalized[..at].trim_end()),
        None => normalized,
    }
}

/// Extracts the host (with optional port) from an `http(s)://` URL, falling back to the raw value.
fn host_of(url: &str) -> &str {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    if host.is_empty() { trimmed } else { host }
}

/// Formats a tool call as `Label · target` (or `Label` alone when no target is present).
pub fn format_action(call: &Call) -> String {
    let a = &call.args;
    let raw = |key: &str| a.get("rawInput").and_then(|i| i.get(key));

    let (label, target): (String, Option<String>) =
        if let Some((connector, tool)) = call.tool.split_once("__") {
            let aim = chat::aim(call);
            let detail = if aim == call.tool {
                tool.to_owned()
            } else {
                aim.into_owned()
            };
            (connector.to_owned(), Some(detail))
        } else {
            match call.tool.as_str() {
                "browser" => {
                    let target = first_str([a.get("url"), raw("url")])
                        .map(host_of)
                        .or_else(|| first_str([a.get("title"), a.get("action"), a.get("selector")]))
                        .map(str::to_owned);
                    ("Browser".to_owned(), target)
                }
                "desktop" | "computer" => {
                    let target = first_str([
                        a.get("app"),
                        a.get("application"),
                        a.get("window"),
                        a.get("title"),
                        a.get("action"),
                    ])
                    .map(str::to_owned);
                    ("Desktop".to_owned(), target)
                }
                "run" | "execute" => {
                    let target = first_str([a.get("command"), raw("command")]).map(str::to_owned);
                    ("Running command".to_owned(), target)
                }
                "read" => {
                    let target = first_str([a.get("path"), raw("path"), raw("file_path")])
                        .map(str::to_owned);
                    ("Reading".to_owned(), target)
                }
                "write" => {
                    let target = first_str([a.get("path"), raw("path"), raw("file_path")])
                        .map(str::to_owned);
                    ("Writing".to_owned(), target)
                }
                "edit" | "change" => {
                    let target = first_str([a.get("path"), raw("path"), raw("file_path")])
                        .map(str::to_owned);
                    ("Editing".to_owned(), target)
                }
                "search" => {
                    let target = first_str([a.get("pattern"), raw("pattern"), a.get("query")])
                        .map(str::to_owned);
                    ("Searching".to_owned(), target)
                }
                "fetch" => {
                    let target = first_str([a.get("url"), raw("url")])
                        .map(host_of)
                        .map(str::to_owned);
                    ("Fetching".to_owned(), target)
                }
                "agent" | "fan_out" => ("Asking helpers".to_owned(), None),
                "web_search" => {
                    let target = first_str([a.get("query"), raw("query")]).map(str::to_owned);
                    ("Web search".to_owned(), target)
                }
                other => {
                    let aim = chat::aim(call);
                    let target = (aim != other).then(|| aim.into_owned());
                    (other.to_owned(), target)
                }
            }
        };

    match target
        .map(|t| truncate_target(&t))
        .filter(|t| !t.is_empty())
    {
        Some(t) => format!("{label} · {t}"),
        None => label,
    }
}

#[cfg(feature = "gui")]
mod ui {
    use super::extract;
    use crate::app::App;
    use crate::attention;
    use crate::controls::{self, Tip};
    use crate::forms::{self, Kind};
    use crate::helpers;
    use crate::state::Bot;
    use crate::tokens::*;
    use weft::{Align, Cursor, Cx, Edges, El, Role, col, row, text};

    type V = El<App>;

    pub const STRIP: &str = "live-status-strip";
    pub const DOT: &str = "live-status-dot";
    pub const TEXT: &str = "live-status-text";
    pub const STEP: &str = "live-status-step";
    pub const PAUSE: &str = "live-status-pause";
    pub const STOP: &str = "live-status-stop";
    pub const HELPERS: &str = "live-status-helpers";

    /// The strip directly above the composer while the bot executes tool steps in the open
    /// conversation: what it is doing, and, while it has helpers at work, a line for each.
    pub fn view(app: &App, cx: &Cx, bot: &Bot, k: &Tokens) -> Option<V> {
        if !app.state.loaded
            || !app.working()
            || app.state.open.as_ref().is_none_or(|o| o.bot != bot.id)
        {
            return None;
        }
        let active_conv = app
            .state
            .open
            .as_ref()
            .and_then(|o| o.conversation.as_deref());
        let conv_running = app.state.running
            || active_conv.is_some_and(|cid| {
                app.state
                    .conversations
                    .iter()
                    .any(|c| c.id == cid && c.busy)
            });
        let status = extract(conv_running, &app.state.items)?;
        let at_work = app.at_work().filter(|i| !i.agents.is_empty());
        let says = at_work
            .and_then(|i| attention::at_work(i.agents.len()))
            .unwrap_or(status.summary);
        let step_badge =
            controls::tag(k, &format!("Step {}", status.step), weft_kit::Tone::Neutral).key(STEP);
        let bot_id = bot.id.clone();
        let pause_btn = controls::small(k, PAUSE.to_owned(), "Pause", "Pause", bot.paused)
            .tip("Pause the bot")
            .on_press(move |app: &mut App| crate::palette::pause(app, Some(&bot_id), true));
        let stop_btn = forms::action(k, STOP, "Stop", Kind::Danger, true, true)
            .tip(match at_work {
                Some(_) => "Stop the turn and its helpers",
                None => "Stop the turn",
            })
            .on_press(|app: &mut App| app.stop());
        let head = row()
            .label(&says)
            .gap(SPACE_2)
            .align(Align::Center)
            .h(CONTROL_H_SMALL)
            .pad_xy(SPACE_2, 0.0)
            .w(0.0)
            .grow(1.0);
        let words = [
            helpers::mark(
                cx,
                DOT.to_owned(),
                k.lit,
                (status.active || at_work.is_some()).then_some(0),
            ),
            text(&says)
                .key(TEXT)
                .max_lines(1)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .weight(500)
                .color(k.fg)
                .w(0.0)
                .grow(1.0),
        ];
        let line = |head: V| {
            row()
                .gap(SPACE_2)
                .align(Align::Center)
                .shrink(0.0)
                .child(head)
                .child(step_badge)
                .child(pause_btn)
                .child(stop_btn)
        };
        let strip = match at_work {
            Some(item) => {
                let open = !app.helpers_shut;
                controls::fold_beside(
                    STRIP,
                    head.radius(RADIUS_M)
                        .hover_fill(k.bg_hover)
                        .cursor(Cursor::Pointer)
                        .focus_ring(k.accent)
                        .child(controls::chevron(open, k.fg_muted))
                        .children(words),
                    line,
                    open,
                    |app: &mut App, open| app.helpers_shut = !open,
                    || {
                        col()
                            .key(HELPERS)
                            // Under the mark of the head, past its arrow.
                            .pad_edges(Edges {
                                top: SPACE_1,
                                right: 0.0,
                                bottom: 0.0,
                                left: SPACE_2 + SIZE_SMALL + SPACE_2,
                            })
                            .child(helpers::lines(app, cx, item, "strip", k))
                    },
                )
            }
            None => col().key(STRIP).child(line(head.children(words))),
        };
        Some(
            col()
                .key("live-status")
                .role(Role::Status)
                .label(&says)
                .shrink(0.0)
                // What is pressed is as far from each edge, and its corner follows the tile's.
                .pad(SPACE_2)
                .radius(RADIUS_BUBBLE)
                .fill(k.bg_soft)
                .child(strip),
        )
    }
}

#[cfg(feature = "gui")]
pub use ui::{DOT, HELPERS, PAUSE, STEP, STOP, STRIP, TEXT, view};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::Said;

    fn j(src: &str) -> Json {
        serde_json::from_str(src).unwrap()
    }

    fn user(id: i64) -> Item {
        Item::User(Said {
            id,
            text: "go".to_owned(),
            nonce: format!("n{id}"),
            ..Said::default()
        })
    }

    fn call(id: i64, tool: &str, args: &str, done: bool) -> Item {
        Item::Tool(Call {
            id,
            call: format!("c{id}"),
            tool: tool.to_owned(),
            args: j(args),
            output: done.then(|| "ok".to_owned()),
            ..Call::default()
        })
    }

    #[test]
    fn idle_or_toolless_turns_omit_the_live_status_strip() {
        let with_tool = [
            user(1),
            call(2, "browser", r#"{"url":"https://example.com/a"}"#, false),
        ];
        assert_eq!(extract(false, &with_tool), None);
        assert_eq!(extract(true, &[user(1)]), None);
        // Only a plan checklist item does not trigger the live tool strip.
        let plan_only = [
            user(1),
            call(
                2,
                "plan",
                r#"{"steps":[{"step":"x","status":"in_progress"}]}"#,
                false,
            ),
        ];
        assert_eq!(extract(true, &plan_only), None);
    }

    #[test]
    fn ended_turn_omits_live_status_strip_even_if_running_is_true() {
        let ended_turn = [
            user(1),
            call(2, "browser", r#"{"url":"https://example.com/a"}"#, true),
            Item::Ended {
                id: 3,
                reason: "aborted".to_owned(),
                error: None,
                plan_limit: None,
            },
        ];
        assert_eq!(extract(true, &ended_turn), None);

        // An earlier ended turn does not suppress a newer active turn.
        let resumed = [
            user(1),
            call(2, "read", r#"{"path":"old.txt"}"#, true),
            Item::Ended {
                id: 3,
                reason: "aborted".to_owned(),
                error: None,
                plan_limit: None,
            },
            user(4),
            call(5, "run", r#"{"command":"cargo test"}"#, false),
        ];
        assert_eq!(
            extract(true, &resumed),
            Some(LiveStatus {
                summary: "Running command · cargo test".to_owned(),
                step: 1,
                active: true,
            })
        );
    }

    #[test]
    fn active_tool_target_and_step_count_are_extracted_from_current_turn_only() {
        let items = [
            // Previous turn's tool call must not count toward this turn's steps.
            user(1),
            call(2, "read", r#"{"path":"old.txt"}"#, true),
            Item::Reply {
                id: 3,
                text: "done".to_owned(),
            },
            // Current turn: 3 tool steps, latest still in flight.
            user(4),
            call(5, "read", r#"{"path":"README.md"}"#, true),
            call(6, "run", r#"{"command":"cargo test"}"#, true),
            call(
                7,
                "browser",
                r#"{"url":"https://docs.example.com/guide?tab=1"}"#,
                false,
            ),
        ];
        assert_eq!(
            extract(true, &items),
            Some(LiveStatus {
                summary: "Browser · docs.example.com".to_owned(),
                step: 3,
                active: true,
            })
        );
    }

    #[test]
    fn desktop_command_and_long_targets_format_and_truncate_cleanly() {
        let desktop = Call {
            tool: "desktop".to_owned(),
            args: j(r#"{"app":"Terminal"}"#),
            ..Call::default()
        };
        assert_eq!(format_action(&desktop), "Desktop · Terminal");

        let cmd = Call {
            tool: "run".to_owned(),
            args: j(r#"{"command":"cargo test --workspace\n  --locked"}"#),
            ..Call::default()
        };
        assert_eq!(
            format_action(&cmd),
            "Running command · cargo test --workspace --locked"
        );

        let long_cmd = Call {
            tool: "execute".to_owned(),
            args: j(&format!(r#"{{"command":"{}"}}"#, "x".repeat(80))),
            ..Call::default()
        };
        let formatted = format_action(&long_cmd);
        assert!(formatted.starts_with("Running command · "));
        assert!(formatted.ends_with('…'));
        assert!(
            formatted.chars().count()
                <= "Running command · ".chars().count() + MAX_TARGET_CHARS + 1
        );
    }
}
