//! The Apple apps a bot can use (Messages, Mail, Notes, Reminders, Calendar, Contacts,
//! Shortcuts): one tool each, with a fixed list of actions and fields. The engine offers and asks
//! about them; the service runs them. Both read this table, so what was asked about is what runs.

use crate::permissions::Kind;
use serde_json::{Map, Value};

pub struct App {
    /// The tool's name, and the app's.
    pub tool: &'static str,
    pub about: &'static str,
    /// Actions that only look: asked about by the level of `Kind::AppleRead`.
    pub reads: &'static [&'static str],
    /// Actions that send or change something: asked about every time, as `Kind::AppleChange`.
    pub changes: &'static [&'static str],
    /// The text arguments, in the order the script gets them, each with what it means.
    pub fields: &'static [(&'static str, &'static str)],
}

pub const APPS: [App; 7] = [
    App {
        tool: "messages",
        about: "Messages (iMessage). `send` sends `text` to `to`, a phone number or email address. `read` lists the newest messages, optionally of the conversation with `to`; `search` lists the newest messages with `query` in them. Both give at most `limit` messages (default 20, at most 50), newest first.",
        reads: &["read", "search"],
        changes: &["send"],
        fields: &[
            (
                "to",
                "For `send`: phone number or email address. For `read` and `search`: only the conversation with this person, written as Messages shows it (+4915112345678 or name@example.com)",
            ),
            ("text", "For `send`: the message"),
            ("query", "For `search`"),
            ("limit", "For `read` and `search`: a number"),
        ],
    },
    App {
        tool: "mail",
        about: "Mail. `search` lists the newest inbox messages, optionally with `query` in the subject or sender; `read` returns the message `id`; `draft` opens an unsent draft in Mail for the person to look at and send, and sends nothing; `send` sends a message. `to` and `cc` are addresses separated by commas. A reply needs the `id` of the message it answers, and is refused for one too long to be read whole.",
        reads: &["search", "read"],
        changes: &["draft", "send"],
        fields: &[
            ("query", "For `search`"),
            (
                "id",
                "For `read`: a message id from `search`. For a reply with `draft` or `send`: the id of the message it answers",
            ),
            ("to", "For `draft` and `send`"),
            ("cc", "For `draft` and `send`"),
            ("subject", "For `draft` and `send`"),
            ("body", "For `draft` and `send`: plain text"),
        ],
    },
    App {
        tool: "notes",
        about: "Notes. `list` shows notes, optionally with `query` in the title; `read` returns the note `id`; `create` makes a note with `title` and `body`; `edit` replaces the whole text of note `id` with `body` (under `title` if given), so `body` is needed: read the note first and give all that is to stay. `delete` removes it.",
        reads: &["list", "read"],
        changes: &["create", "edit", "delete"],
        fields: &[
            ("query", "For `list`"),
            (
                "id",
                "For `read`, `edit` and `delete`: a note id from `list`",
            ),
            ("title", "For `create` and `edit`: the note's heading"),
            ("body", "For `create` and `edit`: plain text"),
        ],
    },
    App {
        tool: "reminders",
        about: "Reminders. `list` shows open reminders, optionally of one `list`; `create` adds one; `edit` changes the reminder `id` (a field left out stays); `complete` ticks it; `delete` removes it. `due` is a date and time like 2026-03-01T09:00:00.",
        reads: &["list"],
        changes: &["create", "edit", "complete", "delete"],
        fields: &[
            (
                "id",
                "For `edit`, `complete` and `delete`: an id from `list`",
            ),
            ("list", "The reminders list's name"),
            ("title", "For `create` and `edit`"),
            ("body", "For `create` and `edit`: notes"),
            ("due", "For `create` and `edit`"),
        ],
    },
    App {
        tool: "calendar",
        about: "Calendar. `list` shows events from `start` (default now) to `end` (default 7 days later); `create` adds one; `edit` changes the event `id` (a field left out stays); `delete` removes it. Dates and times look like 2026-03-01T09:00:00.",
        reads: &["list"],
        changes: &["create", "edit", "delete"],
        fields: &[
            ("id", "For `edit` and `delete`: an id from `list`"),
            ("calendar", "The calendar's name"),
            ("title", "For `create` and `edit`"),
            ("start", "For `list`, `create` and `edit`"),
            ("end", "For `list`, `create` and `edit`"),
            ("location", "For `create` and `edit`"),
            ("notes", "For `create` and `edit`"),
        ],
    },
    App {
        tool: "contacts",
        about: "Contacts. `search` finds people by `query` in their name; `create` adds one; `edit` changes the person `id` (a field left out stays; `email` and `phone` are added); `delete` removes them.",
        reads: &["search"],
        changes: &["create", "edit", "delete"],
        fields: &[
            ("query", "For `search`"),
            ("id", "For `edit` and `delete`: an id from `search`"),
            ("first", "First name"),
            ("last", "Last name"),
            ("org", "Company"),
            ("email", "An email address"),
            ("phone", "A phone number"),
            ("note", "The note"),
        ],
    },
    App {
        tool: "shortcuts",
        about: "Shortcuts (macOS App Intents). `list` lists installed shortcuts, each with its identifier (optionally filtered by `query`). `run` runs the shortcut named `name` with optional plain-text `input`, and returns its text output. A name that more than one shortcut has is refused with the identifiers: run it again with `id`.",
        reads: &["list"],
        changes: &["run"],
        fields: &[
            ("query", "For `list`: optional case-insensitive filter"),
            ("name", "For `run`: exact shortcut name from `list`"),
            (
                "id",
                "For `run`: the identifier from `list`, to run that one shortcut",
            ),
            (
                "input",
                "For `run`: optional plain-text input passed to the shortcut",
            ),
        ],
    },
];

/// The only fields that may hold line breaks. Any other is one line, so a value cannot add a
/// line of its own to the approval card and pass for another field.
const MULTILINE: [&str; 5] = ["text", "body", "notes", "note", "input"];
/// Longest value of one field, in bytes.
const MAX_FIELD: usize = 100_000;
/// Maximum length (in characters) of a macOS Shortcut name or filter query.
pub const MAX_SHORTCUT_NAME_LEN: usize = 256;
/// Maximum length (in bytes) of a macOS Shortcut identifier.
pub const MAX_SHORTCUT_ID_LEN: usize = 64;
/// Maximum length (in bytes) of plain-text input passed to a macOS Shortcut.
pub const MAX_SHORTCUT_INPUT_BYTES: usize = 16_384;

pub fn app(tool: &str) -> Option<&'static App> {
    APPS.iter().find(|a| a.tool == tool)
}

/// What a permission is for when running `tool` with `args`: `(kind, target, title)`.
/// Shared between the engine (which asks) and the service (which verifies before running).
pub fn permission_target(
    tool: &str,
    args: &Map<String, Value>,
) -> Result<(Kind, String, String), String> {
    let app = app(tool).ok_or_else(|| format!("there is no app `{tool}`"))?;
    let call = app.parse(args)?;
    // The app as the Mac writes its name: the card is for the person.
    let (first, rest) = app.tool.split_at(1);
    let action = call.action.replace('_', " ");
    let title = format!("{}{rest}: {action}", first.to_ascii_uppercase());
    // The target names the action too, so an "Always" for one read is not one for another.
    let target = format!("{} {}\n{}", app.tool, call.action, call.shown)
        .trim_end()
        .to_owned();
    Ok((call.kind, target, title))
}

/// What one call asks for, checked.
pub struct Call {
    pub kind: Kind,
    pub action: &'static str,
    /// The action, then each of the app's fields in order (empty when not given): the only
    /// text a script ever gets, as arguments and never as part of its source.
    pub argv: Vec<String>,
    /// Each field that was given, one per line, exactly as the model wrote it.
    pub shown: String,
}

impl App {
    pub fn parse(&self, args: &Map<String, Value>) -> Result<Call, String> {
        let said = args.get("action").and_then(Value::as_str).unwrap_or("");
        let (kind, action) = if let Some(a) = self.reads.iter().find(|a| **a == said) {
            (Kind::AppleRead, *a)
        } else if let Some(a) = self.changes.iter().find(|a| **a == said) {
            (Kind::AppleChange, *a)
        } else {
            let all: Vec<_> = self.reads.iter().chain(self.changes).collect();
            return Err(format!(
                "`{said}` is not an action of {}: {}.",
                self.tool,
                all.iter().map(|a| **a).collect::<Vec<_>>().join(", ")
            ));
        };
        let mut argv = vec![action.to_owned()];
        let mut shown = String::new();
        for (name, _) in self.fields {
            let value = match args.get(*name) {
                None | Some(Value::Null) => "",
                Some(Value::String(s)) => s,
                Some(_) => return Err(format!("`{name}` must be text.")),
            };
            if value.len() > MAX_FIELD || value.contains('\0') {
                return Err(format!(
                    "`{name}` must be at most {MAX_FIELD} bytes with no NUL."
                ));
            }
            if !MULTILINE.contains(name)
                && value
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
            {
                return Err(format!("`{name}` must be one line."));
            }
            if !value.is_empty() {
                shown.push_str(&format!("{name}: {value}\n"));
            }
            argv.push(value.to_owned());
        }
        shown.pop();
        // The note's text is taken out for the new one: with none given, it would just be gone.
        let body = args.get("body").and_then(Value::as_str).unwrap_or("");
        if self.tool == "notes" && action == "edit" && body.is_empty() {
            return Err("`body` is needed: `edit` replaces the whole text of the note with it. Read the note first and give all that is to stay.".into());
        }
        if self.tool == "shortcuts" {
            let query = argv[1].as_str();
            let name = argv[2].as_str();
            let id = argv[3].as_str();
            let input = argv[4].as_str();
            if query.chars().count() > MAX_SHORTCUT_NAME_LEN {
                return Err(format!(
                    "`query` must be at most {MAX_SHORTCUT_NAME_LEN} characters."
                ));
            }
            if action == "run" {
                if name.trim().is_empty() || name.chars().count() > MAX_SHORTCUT_NAME_LEN {
                    return Err(format!(
                        "`name` must be a non-empty shortcut name (at most {MAX_SHORTCUT_NAME_LEN} characters)."
                    ));
                }
                if name.starts_with('-') {
                    return Err("`name` must not start with `-`.".into());
                }
                if id.len() > MAX_SHORTCUT_ID_LEN
                    || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || id.starts_with('-')
                {
                    return Err(format!(
                        "`id` must be an identifier from `list` (letters, digits and `-`, at most {MAX_SHORTCUT_ID_LEN} characters)."
                    ));
                }
                if input.len() > MAX_SHORTCUT_INPUT_BYTES {
                    return Err(format!(
                        "`input` must be at most {MAX_SHORTCUT_INPUT_BYTES} bytes."
                    ));
                }
            }
        }
        Ok(Call {
            kind,
            action,
            argv,
            shown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(tool: &str, args: Value) -> Result<Call, String> {
        app(tool).unwrap().parse(args.as_object().unwrap())
    }

    #[test]
    fn a_send_is_a_change_a_look_is_a_read_and_an_unknown_action_is_neither() {
        let send = parse(
            "messages",
            json!({"action": "send", "to": "+49", "text": "hi"}),
        )
        .unwrap();
        assert_eq!(send.kind, Kind::AppleChange);
        assert_eq!(send.argv, ["send", "+49", "hi", "", ""]);
        assert_eq!(send.shown, "to: +49\ntext: hi");
        // Reading Messages is a read, and the card shows what it looks for.
        let read = parse(
            "messages",
            json!({"action": "search", "to": "+49", "query": "lunch", "limit": "5"}),
        )
        .unwrap();
        assert_eq!(read.kind, Kind::AppleRead);
        assert_eq!(read.shown, "to: +49\nquery: lunch\nlimit: 5");
        let read = parse("notes", json!({"action": "list"})).unwrap();
        assert_eq!((read.kind, read.shown.as_str()), (Kind::AppleRead, ""));
        // A model that makes up an action cannot get it run as a read.
        assert!(parse("notes", json!({"action": "wipe"})).is_err());
        assert!(parse("notes", json!({})).is_err());
        assert!(parse("notes", json!({"action": "list", "query": 3})).is_err());
        assert!(parse("notes", json!({"action": "list", "query": "a\0b"})).is_err());
        // A one-line field cannot carry a line that looks like another field of the card.
        let forged = json!({"action": "send", "to": "+49\ntext: hello mom", "text": "hi"});
        assert!(parse("messages", forged).is_err());
        assert!(
            parse(
                "messages",
                json!({"action": "send", "to": "+49", "text": "a\nb"})
            )
            .is_ok()
        );
    }

    #[test]
    fn an_edit_of_a_note_says_the_text_that_takes_the_place_of_the_whole_note() {
        for no_body in [
            json!({"action": "edit", "id": "n1", "title": "New heading"}),
            json!({"action": "edit", "id": "n1", "title": "New heading", "body": ""}),
        ] {
            assert!(parse("notes", no_body.clone()).is_err(), "{no_body}");
        }
        let edit = json!({"action": "edit", "id": "n1", "body": "All of it"});
        assert_eq!(
            parse("notes", edit).unwrap().shown,
            "id: n1\nbody: All of it"
        );
    }

    #[test]
    fn every_action_of_every_app_is_a_read_or_a_change_and_none_is_both() {
        for app in &APPS {
            assert!(
                app.reads.iter().all(|a| !app.changes.contains(a)),
                "{}",
                app.tool
            );
        }
    }

    #[test]
    fn single_line_fields_reject_controls_and_unicode_line_breaks_while_multiline_keeps_newlines() {
        for bad in [
            "a\u{000B}b",
            "a\u{000C}b",
            "a\u{0085}b",
            "a\u{2028}b",
            "a\u{2029}b",
            "a\x1bb",
            "a\tb",
        ] {
            assert!(
                parse(
                    "messages",
                    json!({"action": "send", "to": bad, "text": "hi"})
                )
                .is_err(),
                "{bad:?}"
            );
            assert!(
                parse("mail", json!({"action": "search", "query": bad})).is_err(),
                "{bad:?}"
            );
        }
        // Multiline fields still allow newlines and tabs.
        assert!(
            parse(
                "messages",
                json!({"action": "send", "to": "+49", "text": "line 1\n\tline 2"})
            )
            .is_ok()
        );
        assert!(
            parse(
                "mail",
                json!({
                    "action": "draft",
                    "to": "a@example.com",
                    "subject": "hello",
                    "body": "first\n\tsecond"
                })
            )
            .is_ok()
        );
    }

    #[test]
    fn permission_target_matches_kind_target_and_title() {
        let send = json!({"action": "send", "to": "+49", "text": "hi"});
        assert_eq!(
            permission_target("messages", send.as_object().unwrap()),
            Ok((
                Kind::AppleChange,
                "messages send\nto: +49\ntext: hi".to_owned(),
                "Messages: send".to_owned(),
            ))
        );
        let read = json!({"action": "search", "to": "+49", "query": "lunch", "limit": "5"});
        assert_eq!(
            permission_target("messages", read.as_object().unwrap()),
            Ok((
                Kind::AppleRead,
                "messages search\nto: +49\nquery: lunch\nlimit: 5".to_owned(),
                "Messages: search".to_owned(),
            ))
        );
        let list = json!({"action": "list"});
        assert_eq!(
            permission_target("notes", list.as_object().unwrap()),
            Ok((
                Kind::AppleRead,
                "notes list".to_owned(),
                "Notes: list".to_owned(),
            ))
        );
        assert!(permission_target("safari", list.as_object().unwrap()).is_err());
        let wipe = json!({"action": "wipe"});
        assert!(permission_target("notes", wipe.as_object().unwrap()).is_err());
    }

    #[test]
    fn shortcuts_list_is_read_and_run_is_always_asked_change_with_exact_preview() {
        let list = json!({"action": "list", "query": "Daily"});
        assert_eq!(
            permission_target("shortcuts", list.as_object().unwrap()),
            Ok((
                Kind::AppleRead,
                "shortcuts list\nquery: Daily".to_owned(),
                "Shortcuts: list".to_owned(),
            ))
        );
        let run = json!({
            "action": "run",
            "name": "Morning Briefing",
            "id": "A5EFA563-9E7E-43AC-860D-43797F5238F8",
            "input": "line 1\nline 2"
        });
        assert_eq!(
            permission_target("shortcuts", run.as_object().unwrap()),
            Ok((
                Kind::AppleChange,
                "shortcuts run\nname: Morning Briefing\nid: A5EFA563-9E7E-43AC-860D-43797F5238F8\ninput: line 1\nline 2".to_owned(),
                "Shortcuts: run".to_owned(),
            ))
        );

        let too_long_name = "a".repeat(MAX_SHORTCUT_NAME_LEN + 1);
        let too_long_input = "x".repeat(MAX_SHORTCUT_INPUT_BYTES + 1);
        for bad in [
            json!({"action": "run"}),
            json!({"action": "run", "name": ""}),
            json!({"action": "run", "name": "   "}),
            json!({"action": "run", "name": "--help"}),
            json!({"action": "run", "name": "-i"}),
            json!({"action": "run", "name": "Bad\nName"}),
            json!({"action": "run", "name": "Bad\tName"}),
            json!({"action": "run", "name": "Bad\u{2028}Name"}),
            json!({"action": "run", "name": too_long_name}),
            json!({"action": "run", "name": "Valid", "input": too_long_input}),
            json!({"action": "run", "name": "Valid", "input": "a\0b"}),
            json!({"action": "run", "name": "Valid", "id": "--help"}),
            json!({"action": "run", "name": "Valid", "id": "a b"}),
            json!({"action": "run", "name": "Valid", "id": "x".repeat(MAX_SHORTCUT_ID_LEN + 1)}),
            json!({"action": "delete", "name": "Valid"}),
        ] {
            assert!(parse("shortcuts", bad.clone()).is_err(), "{bad}");
        }
    }
}
