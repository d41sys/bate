//! A made-up service on a Unix socket: what a picture or a test of the window talks to instead
//! of the real one. It says `hello`, answers the requests a window makes with a small world of
//! made-up bots, and records every request so that a test can wait for the one it expects.
//!
//! Nothing here is the service: it keeps no state of its own beyond a transcript for each bot, and
//! it says only what the window's own tests and pictures need.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::coming_up::{Event, Reading, Source};
use crate::times::Fixed;

/// How long a test waits for a request before it says it never came: a safety for a test that
/// would otherwise hang, not a time anything depends on.
const PATIENCE: Duration = Duration::from_secs(30);

/// When the first entry of a made-up transcript was written, in Unix milliseconds: the morning
/// of the day `app::picture_now` is in.
pub fn day_start() -> i64 {
    Fixed(0).ms(2026, 11, 30, 9, 30)
}

/// What `list_today` says in the pictures of a filled Today: today's Brief with an action that
/// waits and one that is over, an older card that still waits, runs of today and of last night,
/// and what two bots spent.
pub fn filled_today() -> Value {
    let at = |day: u32, hour: u32, minute: u32| Fixed(0).ms(2026, 11, day, hour, minute);
    let action = |id: &str, status: &str, preview: &str| {
        json!({"id": id, "label": "Send frost alert", "preview": preview,
            "tool": "probe__send_email", "arguments": {"body": "Frost tonight."},
            "editableFields": ["body"], "risk": "high", "status": status, "revision": 1})
    };
    let card = |id: &str, at: i64, actions: Vec<Value>| {
        json!({"id": id, "bot": "b1", "conversation": "c-b1", "title": "Morning orchard brief",
            "summary": "Frost alert overnight; watering paused.", "atMs": at, "actions": actions})
    };
    let run = |routine: &str, name: &str, run: Value| json!({"bot": "b1", "routine": routine, "name": name, "run": run});
    json!({
        "briefs": [
            card("new", at(30, 6, 0), vec![
                action("a1", "pending", "To: team@orchard\nBody: Frost tonight."),
                action("a2", "completed", "To: ada@orchard\nBody: Done."),
            ]),
            card("old", at(29, 23, 0), vec![
                action("a1", "pending", "To: team@orchard\nBody: An older one."),
            ]),
        ],
        "runs": [
            run("r1", "Now", json!({"atMs": at(30, 21, 40), "outcome": "sent", "runId": "1"})),
            run("r2", "Morning digest", json!({"atMs": at(30, 7, 0), "outcome": "done", "runId": "2"})),
            run("r3", "Watch", json!({"atMs": at(30, 6, 30), "outcome": "silent", "runId": "3",
                "error": "Nothing new since yesterday."})),
            run("r4", "Mail", json!({"atMs": at(29, 23, 30), "outcome": "failed", "runId": "4",
                "error": "The model server refused the request."})),
            run("r5", "Backup", json!({"atMs": at(29, 23, 0), "outcome": "skipped", "reason": "busy"})),
            run("r6", "Harvest notes for everyone who helps in the orchard and for the water board", json!({"atMs": at(29, 19, 0), "outcome": "missed",
                "missedCount": 3, "firstMissedAtMs": at(29, 17, 0)})),
        ],
        "spend": [
            {"bot": "b1", "input": 188_000, "cached": 0, "output": 400, "cents": 112},
            {"bot": "b2", "input": 1_200, "cached": 0, "output": 40, "cents": 1},
        ],
    })
}

/// Messages that were written and not sent: of several bots, one young enough that Today leaves it
/// out, one more than Today shows, and a long one with lines.
pub fn leave_unsent(data: &mut Data) {
    const HOUR: i64 = 3_600_000;
    for (id, age, text) in [
        ("c-b6", HOUR / 2, "And what about the hedge?"),
        (
            "c-b1-plums",
            3 * HOUR,
            "Less sugar next time, and write down how long it boiled",
        ),
        (
            "c-b2",
            5 * HOUR,
            "Before you go on with the letter:\n\n- say who it is from\n- leave out the prices, they \
             change every week\n- and ask whether they still want the crates back, because the \
             shed is full of them and nobody has come by since the spring",
        ),
        ("c-b1-pears", 26 * HOUR, "Which ones first?"),
        (
            "c-b5",
            50 * HOUR,
            "Could you compare the two offers for the water tank once more",
        ),
        ("c-b4", 75 * HOUR, "When is high tide on Saturday?"),
        ("c-b3", 150 * HOUR, "Never mind the fence"),
    ] {
        data.drafts.insert(id.into(), text.into());
        (data.draft_times).insert(id.into(), crate::app::picture_now() - age);
    }
}

/// `n` things that did not reach a chat, as `list_today` lists them: the first is a routine's
/// reply, and among the rest is one of each kind a line can show.
pub fn undelivered(n: usize) -> Value {
    let now = crate::app::picture_now();
    let offline = "Telegram could not be reached. Is this Mac online?";
    (0..n)
        .map(|i| {
            let mut one = json!({"id": i + 1, "bot": "b1", "channel": "telegram",
                "chatName": "Ada", "routine": "r2", "name": "Morning digest", "file": null,
                "why": offline, "atMs": now - i as i64 * 5_400_000, "sending": false});
            let changed = match i {
                1 => json!({"sending": true, "file": "orchard-plan.pdf"}),
                2 => json!({"routine": "", "name": null, "chatName": null,
                    "why": "This chat is no longer paired. Pair it again in the bot's Channels first."}),
                3 => json!({"bot": "b2", "channel": "discord",
                    "chatName": "Everyone who helps with the harvest on the northern slope",
                    "file": "minutes-of-the-meeting-about-the-irrigation-of-the-northern-slope-final.docx",
                    "why": format!("Discord refused it: {}.", "the request was not understood by the server; ".repeat(11).trim_end_matches("; "))}),
                4 => json!({"routine": "gone", "name": null,
                    "why": "Telegram could not be reached. Is this Mac online? An earlier try may have arrived: look in the chat before you try again. The start of the message is in the chat: Try again sends only the rest."}),
                _ => json!({}),
            };
            for (key, value) in changed.as_object().into_iter().flatten() {
                one[key] = value.clone();
            }
            one
        })
        .collect()
}

/// Calendars that say what they are told to, and count how often they were read. None: macOS asks,
/// and nobody answers.
pub struct Calendars {
    pub says: Option<Reading>,
    pub read: AtomicUsize,
}

impl Source for Calendars {
    fn read(&self, _: i64, _: i64, _: bool, done: Box<dyn FnOnce(Reading) + Send>) {
        self.read.fetch_add(1, Ordering::SeqCst);
        if let Some(says) = self.says.clone() {
            done(says);
        }
    }
}

/// Gives the window the made-up calendars `name` (`--calendar`); all but `off` are shown from the
/// start, and `asking` once the button is pressed.
pub fn calendar(page: &mut crate::coming_up::Page, name: &str) -> Result<(), String> {
    let at = |day: u32, hour: u32, minute: u32| Fixed(0).ms(2026, 11, day, hour, minute);
    let tomorrow = at(30, 0, 0) + 86_400_000;
    let hours = |hours: i64, minutes: i64| (hours * 60 + minutes) * 60_000;
    let event = |title: &str, place: &str, calendar: &str, start: i64, end: i64| Event {
        title: title.into(),
        place: place.into(),
        calendar: calendar.into(),
        start,
        end,
        ..Event::default()
    };
    let all_day = |title: &str| Event {
        all_day: true,
        ..event(
            title,
            "",
            "Family",
            tomorrow,
            tomorrow + hours(24, 0) - 1000,
        )
    };
    let events = vec![
        all_day("Ada's birthday"),
        event(
            "Team stand-up",
            "",
            "Work",
            tomorrow + hours(9, 0),
            tomorrow + hours(9, 15),
        ),
        event(
            "Yearly review of the irrigation of the northern slope with everyone who helps with the harvest, the neighbours and the water board",
            "Community hall of the lower village, second floor, the large room at the end of the corridor\nOrchard Lane 128\n4102 Lower Orchard",
            "Orchard and water board",
            tomorrow + hours(11, 0),
            tomorrow + hours(12, 30),
        ),
        event(
            "Harvest supper",
            "The barn",
            "Family",
            at(30, 21, 0),
            at(30, 22, 30),
        ),
        event(
            "Night watch for frost",
            "Northern slope",
            "Work",
            at(30, 23, 30),
            tomorrow + hours(1, 0),
        ),
        all_day("Bins go out"),
        all_day("School is closed"),
        all_day("Rent is due"),
        event("Over already", "", "Work", at(30, 9, 0), at(30, 10, 0)),
    ];
    let says = match name {
        "off" | "events" => Some(Reading::Events(events)),
        "refused" => Some(Reading::Refused),
        "none" => Some(Reading::Events(Vec::new())),
        "no-account" => Some(Reading::NoCalendar),
        "asking" => None,
        _ => return Err(format!("--calendar knows no `{name}`")),
    };
    page.read_from(Arc::new(Calendars {
        says,
        read: AtomicUsize::new(0),
    }));
    if !matches!(name, "off" | "asking") {
        page.start_on();
    }
    Ok(())
}

/// A picture of one pixel, base64, for a step frame the data gives no picture for.
const ONE_PIXEL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

/// The world the service answers with.
#[derive(Debug, Clone, Default)]
pub struct Data {
    pub bots: Vec<Value>,
    pub projects: Vec<Value>,
    /// Each bot's transcript: its rows, as the service numbers them.
    pub transcripts: HashMap<String, Vec<Value>>,
    /// The conversations of a bot, as `list_conversations` says them. A bot that has none here has
    /// the one its transcript is of.
    pub talks: HashMap<String, Vec<Value>>,
    /// The rows of a conversation that is not the one a bot's transcript is of, by its id.
    pub older: HashMap<String, Vec<Value>>,
    /// The questions that wait in each bot's conversation: `question` entries.
    pub questions: HashMap<String, Vec<Value>>,
    /// The messages that wait for each bot's turn to end: `{nonce, text}`.
    pub queue: HashMap<String, Vec<Value>>,
    /// Bots whose prompt queue is currently paused after an abort (`queuePaused`).
    pub queue_paused: HashMap<String, bool>,
    /// Saved unsent drafts keyed by conversation id (`get_draft` / `set_draft`).
    pub drafts: HashMap<String, String>,
    /// When a draft was written, by its conversation; one with none here was written just now.
    pub draft_times: HashMap<String, i64>,
    /// The recorded meetings in the bots' folders (`list_recordings`).
    pub recordings: Vec<String>,
    /// Captured step filmstrip frames keyed by bot id (`list_step_frames`).
    pub step_frames: HashMap<String, Vec<Value>>,
    /// Encoded thumbnail data keyed by frame id (`get_step_frame`).
    pub step_frame_data: HashMap<String, String>,
    /// Items `list_attention` says besides the ones the bots' own questions and turns make.
    pub more_attention: Vec<Value>,
    /// The models `list_models` says.
    pub models: Vec<String>,
    /// What the service keeps of add-ons.
    pub addons: crate::addons_fixture::Addons,
    /// The later turns the bots set for themselves, soonest first: `{id, bot, conversation,
    /// dueMs, note}`. `list_later` leaves `bot` out, as the service does.
    pub later: Vec<Value>,
    /// The most rows `open_bot` gives at once, whatever `limit` asks: the rest is older, and is
    /// read with `before`. None: as many as `limit` says.
    pub page: Option<usize>,
    /// Optional service version included in the initial `hello` frame (`None` leaves it omitted).
    pub version: Option<String>,
}

impl Data {
    /// What a person has who has just started: nothing.
    pub fn nobody() -> Data {
        Data {
            models: vec!["model-one".into(), "model-two".into(), "model-three".into()],
            ..Data::default()
        }
    }

    /// The bots and projects of the pictures: a project of three bots in the states a row can
    /// show, one more in another project, and two in none. `b1` has a conversation to read.
    pub fn sample() -> Data {
        let bot =
            |id: &str, name: &str, color: &str, project: Option<(&str, &str)>, more: Value| {
                let mut b = json!({"id": id, "name": name, "color": color, "createdAt": day_start(),
                "model": "model-one"});
                if let Some((pid, pname)) = project {
                    b["project"] = json!({"id": pid, "name": pname});
                }
                for (k, v) in more.as_object().into_iter().flatten() {
                    b[k] = v.clone();
                }
                b
            };
        let mut data = Data {
            bots: vec![
                bot("b1", "Maple", "#7c5cd6", Some(("p1", "Orchard")), json!({})),
                bot(
                    "b2",
                    "Quill",
                    "#2f8f83",
                    Some(("p1", "Orchard")),
                    json!({"busy": true}),
                ),
                bot(
                    "b3",
                    "Bram",
                    "#c2703d",
                    Some(("p1", "Orchard")),
                    json!({"waiting": true}),
                ),
                bot(
                    "b4",
                    "Moss",
                    "#4a78c9",
                    Some(("p2", "Harbor")),
                    json!({"paused": true}),
                ),
                bot("b5", "Wren", "#b5516f", None, json!({})),
                bot("b6", "Sedge", "#6f8f3d", None, json!({})),
            ],
            projects: vec![
                json!({"id": "p1", "name": "Orchard", "folder": "orchard", "bots": ["b1", "b2", "b3"],
                    "workplace": "field-notes"}),
                json!({"id": "p2", "name": "Harbor", "folder": "harbor", "bots": ["b4"],
                    "connector": {"name": "tide-gauge", "command": "tide-gauge", "args": []}}),
            ],
            transcripts: HashMap::new(),
            models: vec!["model-one".into(), "model-two".into(), "model-three".into()],
            page: None,
            ..Data::default()
        };
        data.transcripts.insert("b1".into(), sample_conversation());
        data.addons = crate::addons_fixture::Addons::sample();
        let now = crate::app::picture_now();
        let talk = |id: &str, title: &str, at: i64, more: Value| {
            let mut c = json!({"id": id, "bot": "b1", "createdAt": at, "touchedAt": at, "title": title,
                "name": "", "pinned": false, "archived": false, "busy": false});
            for (k, v) in more.as_object().into_iter().flatten() {
                c[k] = v.clone();
            }
            c
        };
        data.talks.insert(
            "b1".into(),
            vec![
                talk("c-b1", "Notes about the orchard", day_start(), json!({})),
                talk(
                    "c-b1-frost",
                    "Frost on the apple blossoms",
                    now,
                    json!({"busy": true}),
                ),
                talk(
                    "c-b1-plums",
                    "Plum jam, three ways",
                    now - 25 * 3_600_000,
                    json!({}),
                ),
                talk(
                    "c-b1-pears",
                    "Pruning the pear trees",
                    now - 3 * 86_400_000,
                    json!({"pinned": true}),
                ),
                talk(
                    "c-b1-old",
                    "Last year's harvest",
                    now - 90 * 86_400_000,
                    json!({"archived": true}),
                ),
            ],
        );
        data.older.insert(
            "c-b1-plums".into(),
            numbered(
                vec![
                    json!({"type": "prompt", "nonce": "n-plum", "text": "Which plums make the best jam?"}),
                    json!({"type": "turn_start", "nonce": "n-plum"}),
                    json!({"type": "text", "delta": "The **late blue plums**: they hold their shape."}),
                    json!({"type": "turn_end", "reason": "done"}),
                ],
                now - 25 * 3_600_000,
            ),
        );
        // The pear conversation has a reply that used the web, with its sources. Then the
        // service stopped in the middle of its next turn, and says what became of a file.
        data.older.insert(
            "c-b1-pears".into(),
            numbered(
                vec![
                    json!({"type": "prompt", "nonce": "n-pear", "text": "When do I prune the pear trees?"}),
                    json!({"type": "turn_start", "nonce": "n-pear"}),
                    json!({"type": "tool_start", "call": "c-pear-1", "tool": "web_search",
                        "args": {"query": "when to prune pear trees"}}),
                    json!({"type": "tool_end", "call": "c-pear-1", "isError": false,
                        "output": "1. Pruning pear trees\n   https://www.garden.example/pears/pruning\n   Prune in late winter, before the buds open."}),
                    json!({"type": "tool_start", "call": "c-pear-2", "tool": "web_fetch",
                        "args": {"url": "https://www.garden.example/pears/pruning"}}),
                    json!({"type": "tool_end", "call": "c-pear-2", "isError": false,
                        "output": "Prune in late winter, before the buds open."}),
                    json!({"type": "text", "delta": "In **late winter**, on a dry day, before the buds open. Take out dead and crossing branches first, and leave the rest for the summer."}),
                    json!({"type": "sources", "sources": [
                        {"title": "Pruning pear trees", "url": "https://www.garden.example/pears/pruning"},
                        {"title": "The orchard year, month by month: what to prune, graft, thin and pick, and what to leave alone", "url": "https://orchard-society.example/calendar"},
                        {"title": "", "url": "https://notes.a-very-long-name-of-a-garden.example/2026/winter-work"},
                    ]}),
                    json!({"type": "turn_end", "reason": "done"}),
                    json!({"type": "prompt", "nonce": "n-pear-2", "text": "Write down when to prune each pear tree."}),
                    json!({"type": "turn_start", "nonce": "n-pear-2"}),
                    json!({"type": "text", "delta": "I'll read the notes first, then add a date for each tree."}),
                    json!({"type": "turn_end", "reason": "error", "error": "Bate stopped before the bot was done.",
                        "interrupted": {"mode": "act"}}),
                    json!({"type": "notice", "text": "The bot stopped while it was changing files.\n/work/orchard/notes/pears.md: not changed"}),
                ],
                now - 3 * 86_400_000,
            ),
        );
        // Quill is mid-turn, with two messages waiting behind it.
        data.transcripts.insert(
            "b2".into(),
            numbered(
                vec![
                    json!({"type": "prompt", "nonce": "n-q1", "text": "Rename the crates in the barn folder."}),
                    json!({"type": "turn_start", "nonce": "n-q1"}),
                    json!({"type": "text", "delta": "I'll list the crates first, then rename each one."}),
                ],
                day_start(),
            ),
        );
        data.queue.insert(
            "b2".into(),
            vec![
                json!({"nonce": "n-q2", "text": "And then count what is left."}),
                json!({"nonce": "n-q3", "text": "Tell me when it is done."}),
            ],
        );
        // Bram asks to run a command.
        let ask = json!({"type": "question", "question": "q-bram", "title": "Run a command",
            "options": ["Approve", "Conversation", "Always", "Deny"], "kind": "run",
            "target": "ls -la notes", "folder": "orchard"});
        data.transcripts.insert(
            "b3".into(),
            numbered(
                vec![
                    json!({"type": "prompt", "nonce": "n-b1", "text": "Tidy up the notes folder."}),
                    json!({"type": "turn_start", "nonce": "n-b1"}),
                    json!({"type": "text", "delta": "I need to look at what is in the notes folder first."}),
                    ask.clone(),
                ],
                day_start(),
            ),
        );
        data.questions.insert("b3".into(), vec![ask]);
        // Wren's turn failed, and Sedge's stopped at its step limit: each has its Retry or Continue.
        data.transcripts.insert(
            "b5".into(),
            numbered(
                vec![
                    json!({"type": "prompt", "nonce": "n-w1", "text": "Pack the list for the trip."}),
                    json!({"type": "turn_start", "nonce": "n-w1"}),
                    json!({"type": "turn_end", "reason": "error", "error": "The model could not be reached."}),
                ],
                day_start(),
            ),
        );
        data.transcripts.insert(
            "b6".into(),
            numbered(
                vec![
                    json!({"type": "prompt", "nonce": "n-s1", "text": "Write the weekly report."}),
                    json!({"type": "turn_start", "nonce": "n-s1"}),
                    json!({"type": "text", "delta": "I have the first two sections done."}),
                    json!({"type": "turn_end", "reason": "limit"}),
                    // Nearly full: past the point at which the ring warns.
                    json!({"type": "context", "used": 228_000, "size": 272_000}),
                ],
                day_start(),
            ),
        );
        data.more_attention = vec![
            json!({"bot": "b5", "conversation": "c-b5", "title": "Packing list", "atMs": now - 600_000,
                "busy": false, "questions": [], "line": "That is everything for the trip.", "ended": "done", "error": null}),
            json!({"bot": "b6", "conversation": "c-b6", "title": "Weekly report", "atMs": now - 7_200_000,
                "busy": false, "questions": [], "line": "", "ended": "error", "error": "The model could not be reached."}),
        ];
        // Two later turns wait in the plum conversation, and one in the pear one.
        let due = |day: u32, hour: u32, minute: u32| Fixed(0).ms(2026, 12, day, hour, minute);
        data.later = vec![
            json!({"id": 1, "bot": "b1", "conversation": "c-b1-plums", "dueMs": due(1, 8, 0),
                "note": "Ask whether the jam has set."}),
            json!({"id": 2, "bot": "b1", "conversation": "c-b1-plums", "dueMs": due(3, 17, 30),
                "note": "Ask what to do with the leftover plums."}),
            json!({"id": 3, "bot": "b1", "conversation": "c-b1-pears", "dueMs": due(2, 9, 0),
                "note": "Look at the pear trees again."}),
        ];
        data
    }

    /// `sample`, with `messages` more exchanges in `b1`'s conversation: a long one, to measure.
    pub fn long(messages: usize) -> Data {
        let mut data = Data::sample();
        let rows = data.transcripts.get_mut("b1").expect("b1 has a transcript");
        let mut seq = rows.len() as i64;
        let mut at = rows
            .last()
            .map_or(day_start(), |r| r["at"].as_i64().unwrap_or(0));
        let mut push = |entry: Value| {
            seq += 1;
            at += 4_000;
            rows.push(json!({"seq": seq, "at": at, "entry": entry}));
        };
        for n in 0..messages / 2 {
            push(json!({"type": "prompt", "nonce": format!("n-long-{n}"),
                "text": format!("Question {n}: how does step {n} of the harvest plan go?")}));
            push(json!({"type": "turn_start", "nonce": format!("n-long-{n}")}));
            push(json!({"type": "text", "delta": format!(
                "Step {n} goes in **three parts**: gather, sort and store.\n\n- gather the fruit\n- sort it by size\n- store it in `crate-{n}`\n\nIt takes about a day."
            )}));
            push(json!({"type": "turn_end", "reason": "done"}));
        }
        data
    }

    /// `sample`, with a bot's second question: Bram asks for a secret too.
    pub fn with_secret() -> Data {
        let mut data = Data::sample();
        let ask = json!({"type": "question", "question": "q-secret",
            "title": "Type the password for the shop", "options": ["Deny"], "kind": "secret",
            "secret": {"name": "shop-password", "site": "shop.example"}, "folder": "orchard"});
        if let Some(rows) = data.transcripts.get_mut("b3") {
            let seq = rows.len() as i64 + 1;
            let at = rows
                .last()
                .map_or(day_start(), |r| r["at"].as_i64().unwrap_or(0))
                + 4_000;
            rows.push(json!({"seq": seq, "at": at, "entry": ask.clone()}));
        }
        data.questions.entry("b3".into()).or_default().push(ask);
        data
    }
}

impl Data {
    /// `sample`, with writes that kept the earlier file: the plum note can be undone, and an edit of
    /// the index in a turn of its own cannot, because the file is no longer as the edit left it
    /// (`undo_change` of `k7` is refused with `changed` unless forced).
    pub fn with_changes() -> Data {
        let mut data = Data::sample();
        let rows = data.transcripts.get_mut("b1").expect("b1 has a transcript");
        for row in rows.iter_mut() {
            if row["entry"]["type"] == "tool_end" && row["entry"]["call"] == "t6" {
                row["entry"]["undo"] = json!("k6");
            }
        }
        let mut seq = rows.len() as i64;
        let mut at = rows
            .last()
            .map_or(day_start(), |r| r["at"].as_i64().unwrap_or(0));
        let mut push = |gap_s: i64, entry: Value| {
            seq += 1;
            at += gap_s * 1000;
            rows.push(json!({"seq": seq, "at": at, "entry": entry}));
        };
        push(
            60,
            json!({"type": "prompt", "nonce": "n3", "text": "Link the plums from the index."}),
        );
        push(1, json!({"type": "turn_start", "nonce": "n3"}));
        push(
            2,
            json!({"type": "tool_start", "call": "t7", "tool": "edit",
            "args": {"path": "notes/index.md", "old": "- Plums: no note yet.", "new": "- [Plums](plums.md): a short note."}}),
        );
        push(
            1,
            json!({"type": "tool_end", "call": "t7", "output": "edited notes/index.md", "isError": false, "undo": "k7"}),
        );
        push(
            2,
            json!({"type": "text", "delta": "The index links the plum note now."}),
        );
        push(1, json!({"type": "turn_end", "reason": "done"}));
        data
    }
}

/// What `list_changes` says in the pictures: four files, each in another state.
fn sample_changes() -> Value {
    json!({"source": "git", "git": true, "more": false, "files": [
        {"path": "notes/index.md", "status": "added"},
        {"path": "notes/pears.md", "status": "modified"},
        {"path": "notes/plums.md", "status": "added"},
        {"path": "assets/map.png", "status": "modified"},
    ]})
}

/// What `read_change` says in the pictures for `path`.
fn sample_change(path: &str) -> Value {
    let diff = match path {
        "notes/index.md" => {
            "--- /dev/null\n+++ b/notes/index.md\n@@ -0,0 +1,6 @@\n+# Orchard notes\n+\n+- [Apples](apples.md): three kinds, two are ready.\n+- [Pears](pears.md): pick in late September.\n+- Plums: no note yet.\n+\n"
        }
        "notes/pears.md" => {
            "--- a/notes/pears.md\n+++ b/notes/pears.md\n@@ -1,5 +1,6 @@\n # Pears\n \n-Pick in late September.\n+Pick in late September, when the skin turns from green to yellow.\n+Keep them somewhere cool and dark.\n \n Three trees, all on the south wall.\n@@ -20,3 +21,3 @@ Harvest log\n | 2025 | 41 kg |\n-| 2026 | 38 kg |\n+| 2026 | 44 kg |\n \n"
        }
        "notes/plums.md" => {
            "--- /dev/null\n+++ b/notes/plums.md\n@@ -0,0 +1,3 @@\n+# Plums\n+\n+Not ready until October.\n"
        }
        _ => return json!({"kind": "binary", "diff": ""}),
    };
    json!({"kind": "text", "diff": diff})
}

/// `entries` as rows from `at` on: each 4 s after the one before.
pub(crate) fn numbered(entries: Vec<Value>, at: i64) -> Vec<Value> {
    entries
        .into_iter()
        .enumerate()
        .map(|(n, entry)| json!({"seq": n as i64 + 1, "at": at + 4_000 * n as i64, "entry": entry}))
        .collect()
}

/// `search`: the prompts and replies that hold the words in any case, newest first, at most
/// `limit`; of one conversation, of one bot, or (no `bot`) of every bot's. A reply is its pieces
/// joined, and its `seq` is the first piece's.
fn search(inner: &Inner, request: &Value) -> Value {
    let bots: Vec<String> = match request["bot"].as_str() {
        Some(bot) => vec![bot.to_owned()],
        None => inner
            .data
            .bots
            .iter()
            .filter_map(|b| b["id"].as_str().map(str::to_owned))
            .collect(),
    };
    let limit = request["limit"].as_u64().unwrap_or(50).min(200) as usize;
    let hits: Vec<Value> = bots
        .iter()
        .flat_map(|bot| search_in(inner, bot, request))
        .take(limit)
        .collect();
    json!({"hits": hits})
}

fn search_in(inner: &Inner, bot: &str, request: &Value) -> Vec<Value> {
    let wanted = request["conversation"].as_str();
    let rows = match wanted {
        Some(id) if id != conversation_of(bot) => inner.data.older.get(id),
        _ => inner.data.transcripts.get(bot),
    };
    let words = request["text"].as_str().unwrap_or_default().to_lowercase();
    let limit = request["limit"].as_u64().unwrap_or(50).min(200) as usize;
    // (seq, kind, text) of each prompt and each reply.
    let mut found: Vec<(i64, &str, String)> = Vec::new();
    let mut reply: Option<(i64, String)> = None;
    for row in rows.into_iter().flatten() {
        let (seq, entry) = (row["seq"].as_i64().unwrap_or(0), &row["entry"]);
        if entry["type"] == "text" {
            let delta = entry["delta"].as_str().unwrap_or_default();
            match &mut reply {
                Some((_, whole)) => whole.push_str(delta),
                None => reply = Some((seq, delta.to_owned())),
            }
            continue;
        }
        if let Some((first, whole)) = reply.take() {
            found.push((first, "reply", whole));
        }
        if entry["type"] == "prompt" {
            found.push((
                seq,
                "user",
                entry["text"].as_str().unwrap_or_default().to_owned(),
            ));
        }
    }
    if let Some((first, whole)) = reply {
        found.push((first, "reply", whole));
    }
    found
        .into_iter()
        .rev()
        .filter(|(_, _, text)| !words.is_empty() && text.to_lowercase().contains(&words))
        .take(limit)
        .map(|(seq, kind, text)| {
            json!({"bot": bot, "conversation": wanted.map_or_else(|| conversation_of(bot), str::to_owned),
                "seq": seq, "atMs": day_start(), "kind": kind,
                "snippet": text.chars().take(120).collect::<String>()})
        })
        .collect()
}

/// The conversation `b1` has in the pictures: one exchange with calls, a plan, a reply of
/// Markdown, and a second that is stopped.
fn sample_conversation() -> Vec<Value> {
    let mut rows = Vec::new();
    let mut seq = 0;
    let mut at = day_start();
    let mut push = |gap_s: i64, entry: Value| {
        seq += 1;
        at += gap_s * 1000;
        rows.push(json!({"seq": seq, "at": at, "entry": entry}));
    };
    push(
        0,
        json!({"type": "prompt", "nonce": "n1",
        "text": "Can you tidy up the notes about the orchard and tell me what you changed?"}),
    );
    push(1, json!({"type": "turn_start", "nonce": "n1"}));
    push(
        2,
        json!({"type": "thinking", "delta": "I will read the notes first, then group them by tree."}),
    );
    push(
        3,
        json!({"type": "tool_start", "call": "t1", "tool": "read", "args": {"path": "notes/pears.md"}}),
    );
    push(
        1,
        json!({"type": "tool_end", "call": "t1", "output": "# Pears\n\nPick in late September.", "isError": false}),
    );
    push(
        1,
        json!({"type": "tool_start", "call": "t2", "tool": "read", "args": {"path": "notes/apples.md"}}),
    );
    push(
        1,
        json!({"type": "tool_end", "call": "t2", "output": "# Apples\n\nThree kinds; two are ready.", "isError": false}),
    );
    push(
        1,
        json!({"type": "tool_start", "call": "t3", "tool": "run", "args": {"command": "ls notes | wc -l"}}),
    );
    push(
        1,
        json!({"type": "tool_end", "call": "t3", "output": "2\n", "isError": false}),
    );
    push(
        1,
        json!({"type": "tool_start", "call": "t4", "tool": "run", "args": {"command": "cat notes/plums.md"}}),
    );
    push(
        1,
        json!({"type": "tool_end", "call": "t4", "output": "cat: notes/plums.md: No such file or directory", "isError": true}),
    );
    push(
        2,
        json!({"type": "tool_start", "call": "t5", "tool": "plan", "args": {"steps": [
        {"step": "Read the notes", "status": "done"},
        {"step": "Group the notes by tree", "status": "in_progress"},
        {"step": "Write the index", "status": "pending"}]}}),
    );
    push(
        1,
        json!({"type": "tool_end", "call": "t5", "output": "ok", "isError": false}),
    );
    push(
        3,
        json!({"type": "text", "delta": "I grouped the notes by tree and wrote an index. Here is what changed:\n\n## Changes\n\n- Moved **pears** and **apples** into their own folders\n- Added `notes/index.md` that links to each\n- Left `plums` alone, because there is no note for it yet\n\n---\n\n"}),
    );
    push(
        0,
        json!({"type": "text", "delta": "The index is small:\n\n```rust\nfn ripe(kind: &str) -> bool {\n    // Two of the three kinds are ready.\n    matches!(kind, \"pear\" | \"apple\")\n}\n```\n\n| Tree | Ready | Pick |\n| --- | --- | --- |\n| Pear | yes | September |\n| Apple | yes | October |\n| Plum | no | later |\n\n> Nothing was deleted; every note is still where it was, one folder down.\n\nTell me if you want the plums written up too."}),
    );
    push(1, json!({"type": "turn_end", "reason": "done"}));
    push(
        95,
        json!({"type": "prompt", "nonce": "n2",
        "text": "Yes, please. Start with the plums and keep it short."}),
    );
    push(1, json!({"type": "turn_start", "nonce": "n2"}));
    push(
        3,
        json!({"type": "tool_start", "call": "t6", "tool": "write", "args": {"path": "notes/plums.md"}}),
    );
    push(
        1,
        json!({"type": "tool_end", "call": "t6", "output": "wrote 3 lines", "isError": false}),
    );
    push(
        2,
        json!({"type": "text", "delta": "Started the plum note; it needs a few more facts, so I stopped here."}),
    );
    push(1, json!({"type": "turn_end", "reason": "aborted"}));
    // The engine says how full the model is after each call: a little under half.
    push(
        0,
        json!({"type": "context", "used": 109_000, "size": 272_000}),
    );
    rows
}

/// What the service answers a request of one command with: its data, and frames sent after it.
pub struct Reply {
    pub data: Value,
    pub then: Vec<Value>,
}

impl From<Value> for Reply {
    fn from(data: Value) -> Reply {
        Reply {
            data,
            then: Vec::new(),
        }
    }
}

impl Reply {
    /// The request is refused with `code` and `why`.
    pub fn refused(code: &str, why: &str) -> Reply {
        json!({"refused": {"code": code, "error": why}}).into()
    }
}

type Handler = Arc<dyn Fn(&mut Data, &Value) -> Reply + Send + Sync>;

struct Inner {
    data: Data,
    requests: Vec<Value>,
    /// The next number of an entry pushed into a transcript.
    clock: i64,
    stopping: bool,
    /// The files on their way: the id of an upload, and the name it was given.
    uploads: HashMap<String, String>,
    /// What a test made the service answer in place of its own answer, by command.
    handlers: HashMap<String, Handler>,
    /// The commands the service refuses, with the code and the words of the refusal.
    refusals: HashMap<String, (String, String)>,
    /// The commands whose replies wait to be let go, and the replies that wait, with the window
    /// each is for.
    holding: HashMap<String, Vec<(u64, String, Vec<Value>)>>,
}

struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
    /// The windows' ends of their connections (Quick Ask's panel has one of its own), by number.
    streams: Mutex<Vec<(u64, UnixStream)>>,
}

impl Shared {
    /// A frame the service sends of its own accord: every window hears it.
    fn write(&self, frame: &Value) {
        let line = format!("{frame}\n");
        let mut streams = self.streams.lock().expect("stream lock");
        streams.retain_mut(|(_, stream)| stream.write_all(line.as_bytes()).is_ok());
    }

    /// A reply: only the window that asked hears it.
    fn write_line_to(&self, window: u64, line: &str) {
        let line = format!("{line}\n");
        let mut streams = self.streams.lock().expect("stream lock");
        if let Some((_, stream)) = streams.iter_mut().find(|(n, _)| *n == window) {
            let _ = stream.write_all(line.as_bytes());
        }
    }
}

/// A folder in the system's temporary files that is removed when it is dropped.
struct Folder(PathBuf);

impl Folder {
    /// Where the folders go: the system's temporary files, unless the path to a socket there
    /// would not fit in an address of a socket (about a hundred bytes), and then `/tmp`.
    fn base() -> PathBuf {
        /// The longest name of a folder that happens (seven digits of a process, four of a fixture and
        /// two of a name taken), `/` and the socket.
        const LONGEST: usize = "native-fixture-1234567-1234-12/service.sock".len();
        let base = std::env::temp_dir();
        if base.as_os_str().len() + 1 + LONGEST < 100 {
            base
        } else {
            PathBuf::from("/tmp")
        }
    }

    /// A folder made now, in `base`, and by no one before: a process that was killed leaves its
    /// folder, and the system gives its number to another process, so a name that is taken is
    /// not used again, whatever it holds (a socket that is still there).
    fn fresh(base: &Path, process: u32, n: u32) -> Folder {
        for taken in 0.. {
            let name = if taken == 0 {
                format!("native-fixture-{process}-{n}")
            } else {
                format!("native-fixture-{process}-{n}-{taken}")
            };
            let path = base.join(name);
            match std::fs::create_dir(&path) {
                Ok(()) => return Folder(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!(
                    "cannot make a folder for the socket at {}: {e}",
                    path.display()
                ),
            }
        }
        unreachable!("a name that is free is found")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Fixture {
    socket: PathBuf,
    shared: Arc<Shared>,
    server: Option<JoinHandle<()>>,
    _folder: Folder,
}

impl Fixture {
    /// Starts the service; it answers one window at a time, and the next after it.
    pub fn start(data: Data) -> Fixture {
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let folder = Folder::fresh(&Folder::base(), std::process::id(), n);
        let socket = folder.0.join("service.sock");
        let listener = UnixListener::bind(&socket)
            .unwrap_or_else(|e| panic!("cannot bind the socket {}: {e}", socket.display()));
        let clock = data
            .transcripts
            .values()
            .flat_map(|rows| rows.last())
            .map(|r| r["at"].as_i64().unwrap_or(0))
            .max()
            .unwrap_or_else(day_start);
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                data,
                requests: Vec::new(),
                clock,
                stopping: false,
                uploads: HashMap::new(),
                handlers: HashMap::new(),
                refusals: HashMap::new(),
                holding: HashMap::new(),
            }),
            changed: Condvar::new(),
            streams: Mutex::new(Vec::new()),
        });
        let server = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || serve(listener, shared))
        };
        Fixture {
            socket,
            shared,
            server: Some(server),
            _folder: folder,
        }
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Every request the window has made so far, in order.
    pub fn requests(&self) -> Vec<Value> {
        self.shared.inner.lock().expect("lock").requests.clone()
    }

    /// Waits until a request `found` accepts has been made, and gives it. Panics if none comes.
    pub fn wait_request(&self, mut found: impl FnMut(&Value) -> bool) -> Value {
        let mut inner = self.shared.inner.lock().expect("lock");
        loop {
            if let Some(r) = inner.requests.iter().find(|r| found(r)) {
                return r.clone();
            }
            let (next, timed_out) = self
                .shared
                .changed
                .wait_timeout(inner, PATIENCE)
                .expect("lock");
            inner = next;
            assert!(
                !timed_out.timed_out(),
                "the request never came; those that did: {:?}",
                inner.requests
            );
        }
    }

    /// Writes `entry` at the end of `bot`'s transcript and tells the window, as the service does
    /// for what happens in a conversation the window has open.
    pub fn say(&self, bot: &str, entry: Value) {
        let frame = {
            let mut inner = self.shared.inner.lock().expect("lock");
            record(&mut inner, bot, entry)
        };
        self.shared.write(&frame);
    }

    /// From now on `command` is answered with `data`, whatever it was answered with before.
    pub fn answer(&self, command: &str, data: Value) {
        self.answer_with(command, move |_, _| data.clone());
    }

    /// From now on `command` is answered by `handler`, which is given the service's data (to read
    /// and to change) and the request, and gives the reply's `data`, or a [`Reply`] that also has
    /// frames to send after it.
    pub fn answer_with<R: Into<Reply>>(
        &self,
        command: &str,
        handler: impl Fn(&mut Data, &Value) -> R + Send + Sync + 'static,
    ) {
        let handler: Handler = Arc::new(move |data, request| handler(data, request).into());
        let mut inner = self.shared.inner.lock().expect("lock");
        inner.refusals.remove(command);
        inner.handlers.insert(command.to_owned(), handler);
    }

    /// From now on `command` is refused with `code` and `message`.
    pub fn refuse(&self, command: &str, code: &str, message: &str) {
        let mut inner = self.shared.inner.lock().expect("lock");
        inner
            .refusals
            .insert(command.to_owned(), (code.to_owned(), message.to_owned()));
    }

    /// From now on a reply to `command` is made and kept back, with the frames that follow it,
    /// until [`Fixture::release`]: an answer that comes late.
    pub fn hold(&self, command: &str) {
        let mut inner = self.shared.inner.lock().expect("lock");
        inner.holding.entry(command.to_owned()).or_default();
    }

    /// Sends the replies to `command` that were kept back, and answers it at once again.
    pub fn release(&self, command: &str) {
        let held = self
            .shared
            .inner
            .lock()
            .expect("lock")
            .holding
            .remove(command);
        for (window, reply, frames) in held.into_iter().flatten() {
            self.shared.write_line_to(window, &reply);
            for frame in frames {
                self.shared.write(&frame);
            }
        }
    }

    /// Changes the service's data.
    pub fn change(&self, change: impl FnOnce(&mut Data)) {
        change(&mut self.shared.inner.lock().expect("lock").data);
    }

    /// Sends `frame` to the window, as the service does of its own accord (`later_changed`).
    pub fn send(&self, frame: Value) {
        self.shared.write(&frame);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.shared.inner.lock().expect("lock").stopping = true;
        for (_, stream) in self.shared.streams.lock().expect("lock").drain(..) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        // The server waits in `accept`: a connection lets it see that it is to stop.
        let _ = UnixStream::connect(&self.socket);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
    }
}

/// The conversation id of a bot's transcript.
fn conversation_of(bot: &str) -> String {
    format!("c-{bot}")
}

/// The conversations of `bot`, as `list_conversations` says them; a bot with none listed has the
/// one its transcript is of, which is made here when one is to be changed.
pub(crate) fn talks_of<'a>(data: &'a mut Data, bot: &str, at: i64) -> &'a mut Vec<Value> {
    data.talks.entry(bot.to_owned()).or_insert_with(|| {
        vec![
            json!({"id": conversation_of(bot), "bot": bot, "createdAt": day_start(),
            "touchedAt": at, "title": "Notes about the orchard", "name": "", "pinned": false,
            "archived": false, "busy": false}),
        ]
    })
}

/// A conversation with the start of its draft, as `list_conversations` says it.
fn with_draft(data: &Data, mut conversation: Value) -> Value {
    let id = conversation["id"].as_str().unwrap_or_default();
    if let Some(text) = data.drafts.get(id)
        && conversation["ephemeral"] != true
    {
        let at = data.draft_times.get(id).copied();
        conversation["draftAt"] = json!(at.unwrap_or_else(crate::app::picture_now));
        conversation["draft"] = json!(text.chars().take(80).collect::<String>());
    }
    conversation
}

/// The drafts of every bot, the newest first, as `list_drafts` says them.
fn drafts_of_all(data: &Data) -> Vec<Value> {
    let mut all: Vec<Value> = Vec::new();
    for bot in data.bots.iter().filter_map(|b| b["id"].as_str()) {
        let usual = || {
            vec![
                json!({"id": conversation_of(bot), "title": "Notes about the orchard", "name": ""}),
            ]
        };
        let listed = data.talks.get(bot).cloned().unwrap_or_else(usual);
        all.extend(
            (listed.into_iter())
                .map(|c| with_draft(data, c))
                .filter(|c| c["draft"].is_string())
                .map(|c| {
                    let title = match c["name"].as_str() {
                        Some(name) if !name.is_empty() => name,
                        _ => c["title"].as_str().unwrap_or_default(),
                    };
                    json!({"bot": bot, "conversation": c["id"], "title": title,
                        "draft": c["draft"], "draftAt": c["draftAt"]})
                }),
        );
    }
    all.sort_by_key(|d| std::cmp::Reverse(d["draftAt"].as_i64()));
    all
}

/// Appends `entry` to `bot`'s transcript; the frame that tells a window about it.
fn record(inner: &mut Inner, bot: &str, entry: Value) -> Value {
    inner.clock += 1_000;
    if entry["type"] == "question" {
        inner
            .data
            .questions
            .entry(bot.to_owned())
            .or_default()
            .push(entry.clone());
    }
    let rows = inner.data.transcripts.entry(bot.to_owned()).or_default();
    let seq = rows.last().map_or(0, |r| r["seq"].as_i64().unwrap_or(0)) + 1;
    let at = inner.clock;
    rows.push(json!({"seq": seq, "at": at, "entry": entry.clone()}));
    json!({"type": "transcript", "bot": bot, "conversation": conversation_of(bot),
        "seq": seq, "at": at, "entry": entry})
}

/// Whether a turn runs in `bot`'s conversation: its last turn began and has not ended.
fn running(inner: &Inner, bot: &str) -> bool {
    inner.data.transcripts.get(bot).is_some_and(|rows| {
        rows.iter()
            .rev()
            .find_map(|r| match r["entry"]["type"].as_str() {
                Some("turn_start") => Some(true),
                Some("turn_end") => Some(false),
                _ => None,
            })
            .unwrap_or(false)
    })
}

/// Serves every window that connects, each on a thread of its own: the main window, and Quick
/// Ask's panel beside it. A reply goes to the window that asked; a frame the service sends of its
/// own accord goes to every window.
fn serve(listener: UnixListener, shared: Arc<Shared>) {
    static WINDOWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    for connection in listener.incoming() {
        if shared.inner.lock().expect("lock").stopping {
            return;
        }
        let Ok(stream) = connection else { continue };
        let Ok(reader) = stream.try_clone() else {
            continue;
        };
        let window = WINDOWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        shared.streams.lock().expect("lock").push((window, stream));
        let mut hello = json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 1});
        if let Some(version) = shared.inner.lock().expect("lock").data.version.clone() {
            hello["version"] = json!(version);
        }
        shared.write_line_to(window, &hello.to_string());
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                let Ok(request) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let (reply, frames) = answer(&shared, &request);
                let command = request["type"].as_str().unwrap_or_default();
                match shared.inner.lock().expect("lock").holding.get_mut(command) {
                    Some(held) => {
                        held.push((window, reply, frames));
                        continue;
                    }
                    None => shared.write_line_to(window, &reply),
                }
                for frame in frames {
                    shared.write(&frame);
                }
            }
        });
    }
}

/// The reply to one request, the request kept, and the frames the service sends after the reply.
fn answer(shared: &Shared, request: &Value) -> (String, Vec<Value>) {
    let mut inner = shared.inner.lock().expect("lock");
    inner.requests.push(request.clone());
    shared.changed.notify_all();
    let bot_id = request["bot"].as_str().unwrap_or_default();
    let mut frames = Vec::new();
    let mut failure = None;
    let command = request["type"].as_str().unwrap_or_default();
    if let Some((code, why)) = inner.refusals.get(command).cloned() {
        let reply = json!({"id": request["id"], "type": "response", "command": command,
            "success": false, "error": why, "code": code});
        return (reply.to_string(), frames);
    }
    if let Some(handler) = inner.handlers.get(command).cloned() {
        let Reply { data, then } = handler(&mut inner.data, request);
        if let Some(no) = data.get("refused").filter(|no| no.is_object()) {
            let reply = json!({"id": request["id"], "type": "response", "command": command,
                "success": false, "error": no["error"], "code": no["code"]});
            return (reply.to_string(), then);
        }
        let reply = json!({"id": request["id"], "type": "response", "command": command,
            "success": true, "data": data});
        return (reply.to_string(), then);
    }
    let data = match request["type"].as_str().unwrap_or_default() {
        "hello" => json!({"protocol": 1}),
        "list_bots" => json!({"bots": inner.data.bots}),
        "list_projects" => json!({"projects": inner.data.projects}),
        "list_rooms" => json!({"rooms": []}),
        "list_conversations" => {
            let at = inner.clock;
            let listed = inner.data.talks.get(bot_id).cloned().unwrap_or_else(|| {
                vec![json!({"id": conversation_of(bot_id), "bot": bot_id, "createdAt": day_start(),
                    "touchedAt": at, "title": "Notes about the orchard", "name": "", "pinned": false,
                    "archived": false, "busy": false})]
            });
            let listed: Vec<Value> = (listed.into_iter())
                .map(|c| with_draft(&inner.data, c))
                .collect();
            let usual = conversation_of(bot_id);
            let there = listed.iter().any(|c| c["id"] == usual.as_str());
            let current = if there {
                json!(usual)
            } else {
                listed[0]["id"].clone()
            };
            json!({"conversations": listed, "current": current})
        }
        "open_bot" => {
            let bot = inner
                .data
                .bots
                .iter()
                .find(|b| b["id"] == bot_id)
                .cloned()
                .unwrap_or_else(|| json!({"id": bot_id}));
            let wanted = request["conversation"].as_str();
            let here = conversation_of(bot_id);
            let none = Vec::new();
            let current = wanted.is_none_or(|id| id == here);
            let rows = match wanted {
                Some(id) if id != here => inner.data.older.get(id).unwrap_or(&none),
                _ => inner.data.transcripts.get(bot_id).unwrap_or(&none),
            };
            let (questions, queue) = if current {
                (
                    inner
                        .data
                        .questions
                        .get(bot_id)
                        .cloned()
                        .unwrap_or_default(),
                    inner.data.queue.get(bot_id).cloned().unwrap_or_default(),
                )
            } else {
                (Vec::new(), Vec::new())
            };
            // The newest rows before `before` that `limit` (and the page the service gives) allow;
            // the others are older.
            let before = request["before"].as_i64().unwrap_or(i64::MAX);
            let end = rows.partition_point(|r| r["seq"].as_i64().unwrap_or(0) < before);
            let size = request["limit"]
                .as_u64()
                .map_or(usize::MAX, |l| l as usize)
                .min(inner.data.page.unwrap_or(usize::MAX));
            let start = end.saturating_sub(size);
            let conv_id = wanted.unwrap_or(&here);
            let queue_paused = inner
                .data
                .queue_paused
                .get(bot_id)
                .copied()
                .unwrap_or(false);
            let draft_field = inner
                .data
                .drafts
                .get(conv_id)
                .filter(|d| !d.is_empty())
                .map(|d| format!(r#","draft":{}"#, json!(d)))
                .unwrap_or_default();
            // The history is written straight from the transcript: a long one is not copied.
            let reply = format!(
                r#"{{"id":{},"type":"response","command":"open_bot","success":true,"data":{{"bot":{bot},"conversation":{},"history":{},"more":{},"questions":{},"queue":{},"queuePaused":{}{draft_field}}}}}"#,
                request["id"],
                json!(conv_id),
                serde_json::to_string(&rows[start..end]).expect("rows are JSON"),
                start > 0,
                json!(questions),
                json!(queue),
                queue_paused,
            );
            return (reply, frames);
        }
        "new_conversation" => {
            // It is listed, as the service lists it: with no title until the first reply.
            let clock = inner.clock;
            let ephemeral = request["ephemeral"].as_bool().unwrap_or(false);
            let id = if ephemeral {
                format!("{}-ephemeral", conversation_of(bot_id))
            } else {
                format!("{}-new", conversation_of(bot_id))
            };
            let all = talks_of(&mut inner.data, bot_id, clock);
            if !all.iter().any(|c| c["id"] == id) {
                let mut conv = json!({"id": id, "bot": bot_id, "createdAt": clock, "touchedAt": clock,
                    "title": "", "name": "", "pinned": false, "archived": false, "ephemeral": ephemeral, "busy": false});
                if ephemeral {
                    conv["expiresAt"] = json!(clock + 86_400_000);
                }
                all.push(conv);
            }
            frames.push(json!({"type": "conversations_changed", "bot": bot_id}));
            let mut out = json!({"conversation": id, "ephemeral": ephemeral});
            if ephemeral {
                out["expiresAt"] = json!(clock + 86_400_000);
            }
            out
        }
        "promote_conversation" => {
            let clock = inner.clock;
            let all = talks_of(&mut inner.data, bot_id, clock);
            let mut promoted = false;
            if let Some(talk) = all.iter_mut().find(|c| c["id"] == request["conversation"])
                && talk["ephemeral"] == true
            {
                talk["ephemeral"] = json!(false);
                if let Some(obj) = talk.as_object_mut() {
                    obj.remove("expiresAt");
                }
                promoted = true;
                frames.push(json!({"type": "conversations_changed", "bot": bot_id}));
            }
            json!({"promoted": promoted})
        }
        "mark_seen" => json!({}),
        "context_report" => json!({
            "segments": [
                {"kind": "instructions", "bytes": 4800, "tokens": 1200},
                {"kind": "memory", "bytes": 3200, "tokens": 800},
                {"kind": "skills", "bytes": 2400, "tokens": 600},
                {"kind": "history", "bytes": 40000, "tokens": 10000},
            ],
            "totalTokens": 12600,
            "contextLimit": 200000,
            "outputReservation": 16000,
            "inputRoom": 184000,
            "compactionThreshold": 147200,
            "autoCompactionPending": false,
            "bytesPerToken": 4.0,
        }),
        "get_draft" => {
            let here = conversation_of(bot_id);
            let conv = request["conversation"].as_str().unwrap_or(&here);
            let draft = inner.data.drafts.get(conv).cloned().unwrap_or_default();
            json!({"draft": draft})
        }
        "set_draft" => {
            let here = conversation_of(bot_id);
            let conv = request["conversation"].as_str().unwrap_or(&here).to_owned();
            let text = request["text"].as_str().unwrap_or_default().to_owned();
            inner.data.draft_times.remove(&conv);
            if text.is_empty() {
                inner.data.drafts.remove(&conv);
            } else {
                inner.data.drafts.insert(conv.clone(), text);
            }
            frames.push(json!({"type": "draft_changed", "bot": bot_id, "conversation": conv}));
            json!({})
        }
        "list_drafts" => json!({"drafts": drafts_of_all(&inner.data)}),
        "discard_draft" | "restore_draft" => {
            let conv = request["conversation"].as_str().unwrap_or_default();
            let data = &mut inner.data;
            let now = crate::app::picture_now();
            let there =
                (data.drafts.get(conv)).map(|_| data.draft_times.get(conv).copied().unwrap_or(now));
            let discards = command == "discard_draft";
            if there != (request["draftAt"].as_i64()).filter(|_| discards) {
                let why = if discards {
                    "These words changed meanwhile. Nothing was discarded."
                } else {
                    "Not put back: there are newer words in that conversation."
                };
                let reply = json!({"id": request["id"], "type": "response", "command": command,
                    "success": false, "error": why, "code": "changed"});
                return (reply.to_string(), frames);
            }
            frames.push(json!({"type": "draft_changed", "bot": bot_id, "conversation": conv}));
            if discards {
                data.draft_times.remove(conv);
                json!({"draft": data.drafts.remove(conv)})
            } else {
                let text = request["text"].as_str().unwrap_or_default();
                let at = request["draftAt"].as_i64().unwrap_or(now);
                data.drafts.insert(conv.to_owned(), text.to_owned());
                data.draft_times.insert(conv.to_owned(), at);
                json!({})
            }
        }
        "resume_queue" => {
            inner.data.queue_paused.insert(bot_id.to_owned(), false);
            frames.push(json!({"type": "queue_changed", "bot": bot_id,
                "conversation": conversation_of(bot_id)}));
            json!({"queuePaused": false})
        }
        "list_step_frames" => {
            let frames_list = inner
                .data
                .step_frames
                .get(bot_id)
                .cloned()
                .unwrap_or_default();
            json!({"frames": frames_list})
        }
        "get_step_frame" => {
            let frame_id = request["frameId"].as_str().unwrap_or_default();
            let found = inner
                .data
                .step_frames
                .get(bot_id)
                .and_then(|list| list.iter().find(|f| f["id"] == frame_id))
                .cloned();
            match found {
                Some(frame) => {
                    let data = inner
                        .data
                        .step_frame_data
                        .get(frame_id)
                        .cloned()
                        .unwrap_or_else(|| ONE_PIXEL_PNG.to_owned());
                    json!({"frame": frame, "data": data})
                }
                None => {
                    failure = Some("no such step frame");
                    json!({})
                }
            }
        }
        "list_later" => {
            let conversation = request["conversation"].as_str();
            let later: Vec<Value> = inner
                .data
                .later
                .iter()
                .filter(|l| {
                    l["bot"] == bot_id && conversation.is_none_or(|c| l["conversation"] == c)
                })
                .map(|l| {
                    let mut kept = l.clone();
                    if let Some(fields) = kept.as_object_mut() {
                        fields.remove("bot");
                    }
                    kept
                })
                .collect();
            json!({"later": later})
        }
        "continue_later" => {
            // The service keeps one such turn for a conversation.
            let conversation = &request["conversation"];
            let later = &mut inner.data.later;
            later.retain(|l| l["conversation"] != *conversation || l["resume"].is_null());
            later.push(
                json!({"id": 90, "bot": bot_id, "conversation": conversation,
                "dueMs": request["atMs"], "note": "Goes on by itself after the plan's limit.",
                "resume": request["mode"]}),
            );
            later.sort_by_key(|l| l["dueMs"].as_i64());
            frames.push(json!({"type": "later_changed", "bot": bot_id,
                "conversation": conversation}));
            json!({})
        }
        "cancel_later" => {
            let found = inner
                .data
                .later
                .iter()
                .position(|l| l["bot"] == bot_id && l["id"] == request["later"]);
            let Some(at) = found else {
                let reply = json!({"id": request["id"], "type": "response", "command": command,
                    "success": false, "error": "that later turn is not waiting",
                    "code": "no_such_later"});
                return (reply.to_string(), frames);
            };
            let gone = inner.data.later.remove(at);
            frames.push(json!({"type": "later_changed", "bot": bot_id,
                "conversation": gone["conversation"]}));
            json!({})
        }
        "prompt" => {
            // The service drops the draft with any message it takes.
            let here = conversation_of(bot_id);
            let conv = request["conversation"].as_str().unwrap_or(&here);
            if inner.data.drafts.remove(conv).is_some() {
                frames.push(json!({"type": "draft_changed", "bot": bot_id, "conversation": conv}));
            }
            // A turn that runs, or messages that wait, make the message wait too.
            let waits = running(&inner, bot_id)
                || inner.data.queue.get(bot_id).is_some_and(|q| !q.is_empty());
            if waits {
                inner
                    .data
                    .queue
                    .entry(bot_id.to_owned())
                    .or_default()
                    .push(json!({"nonce": request["nonce"], "text": request["text"]}));
                frames.push(json!({"type": "queue_changed", "bot": bot_id,
                    "conversation": conversation_of(bot_id)}));
                json!({"queued": true})
            } else {
                // A prompt makes an entry of its own, as the service writes one.
                let entry = json!({"type": "prompt", "nonce": request["nonce"], "text": request["text"],
                        "own": true});
                frames.push(record(&mut inner, bot_id, entry));
                json!({})
            }
        }
        "steer" => {
            let entry = json!({"type": "steered", "text": request["text"]});
            frames.push(record(&mut inner, bot_id, entry));
            json!({})
        }
        "search" => search(&inner, request),
        "list_queue" => json!({
            "queue": inner.data.queue.get(bot_id).cloned().unwrap_or_default(),
            "queuePaused": inner.data.queue_paused.get(bot_id).copied().unwrap_or(false),
        }),
        "remove_queued" => {
            if let Some(queue) = inner.data.queue.get_mut(bot_id) {
                queue.retain(|q| q["nonce"] != request["nonce"]);
            }
            frames.push(json!({"type": "queue_changed", "bot": bot_id,
                "conversation": conversation_of(bot_id)}));
            json!({})
        }
        "answer" => {
            let asked = inner.data.questions.entry(bot_id.to_owned()).or_default();
            let before = asked.len();
            let secret = asked
                .iter()
                .any(|q| q["question"] == request["question"] && !q["secret"].is_null());
            if secret && request["choice"] != "Deny" {
                failure = Some(
                    "a secret is given with `answer_secret`; here it can only be refused with `Deny`",
                );
            } else {
                asked.retain(|q| q["question"] != request["question"]);
                if asked.len() == before {
                    failure = Some("no such question");
                } else {
                    frames.push(json!({"type": "question_closed", "bot": bot_id,
                        "conversation": conversation_of(bot_id), "question": request["question"]}));
                }
            }
            json!({})
        }
        "list_models" => json!({"models": inner.data.models}),
        "set_model" if request["conversation"].is_string() => {
            let clock = inner.clock;
            let all = talks_of(&mut inner.data, bot_id, clock);
            if let Some(talk) = all.iter_mut().find(|c| c["id"] == request["conversation"]) {
                let own = request["model"].as_str().is_some_and(|m| !m.is_empty());
                for key in ["model", "effort"] {
                    talk[key] = if own {
                        request[key].clone()
                    } else {
                        Value::Null
                    };
                }
            }
            frames.push(json!({"type": "conversations_changed", "bot": bot_id}));
            json!({})
        }
        "set_model" => {
            if let Some(bot) = inner.data.bots.iter_mut().find(|b| b["id"] == bot_id)
                && let Some(fields) = bot.as_object_mut()
            {
                fields.remove("model");
                fields.remove("effort");
                if request["model"].as_str().is_some_and(|m| !m.is_empty()) {
                    fields.remove("needsModel");
                    fields.insert("model".to_owned(), request["model"].clone());
                    if let Some(effort) = request.get("effort") {
                        fields.insert("effort".to_owned(), effort.clone());
                    }
                }
            }
            frames.push(json!({"type": "bots_changed"}));
            json!({})
        }
        "set_conversation" => {
            let clock = inner.clock;
            let all = talks_of(&mut inner.data, bot_id, clock);
            if let Some(talk) = all.iter_mut().find(|c| c["id"] == request["conversation"]) {
                for key in ["pinned", "archived", "name"] {
                    if let Some(value) = request.get(key) {
                        talk[key] = value.clone();
                    }
                }
                frames.push(json!({"type": "conversations_changed", "bot": bot_id}));
            } else {
                failure = Some("no such conversation");
            }
            json!({})
        }
        "delete_conversation" => {
            let clock = inner.clock;
            let all = talks_of(&mut inner.data, bot_id, clock);
            all.retain(|c| c["id"] != request["conversation"]);
            let current = all.first().map(|c| c["id"].clone());
            frames.push(json!({"type": "conversations_changed", "bot": bot_id}));
            json!({"current": current})
        }
        "archive_conversations" => {
            let clock = inner.clock;
            let mut changed = Vec::new();
            for talk in talks_of(&mut inner.data, bot_id, clock) {
                let asked = request["conversations"]
                    .as_array()
                    .is_some_and(|ids| ids.contains(&talk["id"]));
                if asked && talk["archived"] != request["archived"] {
                    talk["archived"] = request["archived"].clone();
                    changed.push(talk["id"].clone());
                }
            }
            frames.push(json!({"type": "conversations_changed", "bot": bot_id}));
            json!({"conversations": changed})
        }
        "export_chat" => {
            let here = conversation_of(bot_id);
            let id = request["conversation"].as_str().unwrap_or(&here);
            let ext = match request["format"].as_str() {
                Some("json") => "json",
                Some("pdf") => "pdf",
                _ => "md",
            };
            json!({"path": format!("/exports/{id}.{ext}")})
        }
        "ask_aside" => {
            json!({"text": "The frost dates came from the **valley station**, read this morning:\n\n- last frost 14 April\n- first frost 22 October\n\nThe plum trees are not checked yet."})
        }
        "draft_skill" => json!({
            "name": "frost-dates",
            "description": "Look up the last and first frost of a place and note what they mean for the orchard. Use when someone asks when to plant or cover trees.",
            "text": "## When to use it\n\nSomeone asks about frost dates, or plans work that frost can spoil.\n\n## Steps\n\n1. Ask for the place and the year if they are not given.\n2. Read the dates from the weather station nearest to it.\n3. Write both dates in `notes/frost.md`, with the source.\n4. List the trees that flower before the last frost.\n\n## Check\n\n- Both dates are of the year that was asked for.\n- The source is named.",
        }),
        "stop_aside" => json!({}),
        "compact" => json!({}),
        "rewind" => {
            let here = conversation_of(bot_id);
            let conversation = request["conversation"].as_str().unwrap_or(&here).to_owned();
            let rows = if conversation == here {
                inner.data.transcripts.entry(bot_id.to_owned()).or_default()
            } else {
                inner.data.older.entry(conversation.clone()).or_default()
            };
            let at = rows.iter().position(|r| {
                r["entry"]["type"] == "prompt" && r["entry"]["nonce"] == request["entry"]
            });
            match at {
                None => {
                    failure = Some("no such message");
                    json!({})
                }
                Some(at) if request["fork"] == true => {
                    let kept: Vec<Value> = rows[..at].to_vec();
                    let id = format!("{conversation}-fork");
                    inner.data.older.insert(id.clone(), kept);
                    let clock = inner.clock;
                    let all = talks_of(&mut inner.data, bot_id, clock);
                    all.push(
                        json!({"id": id, "bot": bot_id, "createdAt": clock, "touchedAt": clock,
                        "title": "A fork", "name": "", "pinned": false, "archived": false,
                        "busy": false}),
                    );
                    frames.push(json!({"type": "conversations_changed", "bot": bot_id}));
                    json!({"conversation": id})
                }
                Some(at) => {
                    rows.truncate(at);
                    frames.push(json!({"type": "history_changed", "bot": bot_id,
                        "conversation": conversation}));
                    json!({})
                }
            }
        }
        "list_windows" => json!({"windows": [
            {"id": 41, "app": "Notes", "title": "Plum jam, the slow way"},
            {"id": 42, "app": "Safari", "title": "Frost dates for the valley and what to cover first in a cold week"},
            {"id": 43, "app": "Finder", "title": ""},
        ]}),
        "take_picture" => json!({"path": "attachments/screenshot-1.png"}),
        "attach" => {
            let id = match request["upload"].as_str() {
                Some(id) => id.to_owned(),
                None => {
                    let id = format!("u{}", inner.requests.len());
                    let name = request["name"].as_str().unwrap_or_default().to_owned();
                    inner.uploads.insert(id.clone(), name);
                    id
                }
            };
            match inner.uploads.get(&id).cloned() {
                None => {
                    failure = Some("no such upload");
                    json!({})
                }
                Some(name) if request["last"] == true => {
                    inner.uploads.remove(&id);
                    if proto::recording::is_meeting(&name) {
                        inner.data.recordings.push(name.clone());
                    }
                    json!({"path": format!("attachments/{name}")})
                }
                Some(_) => json!({"upload": id}),
            }
        }
        "answer_secret" => {
            let asked = inner.data.questions.entry(bot_id.to_owned()).or_default();
            let found = asked.iter().find(|q| q["question"] == request["question"]);
            if found.is_none() {
                failure = Some("no such question");
            } else if found.is_some_and(|q| q["secret"].is_null()) {
                failure = Some("this question does not ask for a secret");
            } else if request["value"].as_str().is_none_or(str::is_empty) {
                failure = Some("`value` must be one line of 1 to 10000 characters");
            } else {
                asked.retain(|q| q["question"] != request["question"]);
                frames.push(json!({"type": "question_closed", "bot": bot_id,
                    "conversation": conversation_of(bot_id), "question": request["question"]}));
            }
            json!({})
        }
        "list_attention" => {
            let mut items = Vec::new();
            for bot in &inner.data.bots {
                let id = bot["id"].as_str().unwrap_or_default();
                let questions = inner.data.questions.get(id).cloned().unwrap_or_default();
                let busy = bot["busy"] == true;
                if questions.is_empty() && !busy {
                    continue;
                }
                items.push(json!({"bot": id, "conversation": conversation_of(id),
                    "title": "Notes about the orchard", "atMs": inner.clock, "busy": busy,
                    "questions": questions, "line": "", "ended": null, "error": null}));
            }
            items.extend(inner.data.more_attention.iter().cloned());
            json!({"items": items})
        }
        "list_today" => json!({"briefs": [], "runs": [], "spend": [], "missed": []}),
        "get_awake" => json!({"enabled": false, "onBattery": false, "holding": false}),
        "list_proposals" => json!({"vault": null, "proposals": []}),
        "get_vault" => json!({"vault": null}),
        "get_import" => json!({"import": null}),
        "list_changes" => sample_changes(),
        "turn_files" => json!({"files": []}),
        "bot_files" => json!({"files": [], "more": false}),
        "list_recordings" => {
            let all: Vec<Value> = (inner.data.recordings.iter())
                .map(|name| json!({"name": name, "bytes": 24_431_000}))
                .collect();
            json!({"recordings": all})
        }
        "delete_recording" => {
            inner.data.recordings.retain(|name| {
                let of = request["name"].as_str().unwrap_or_default();
                proto::recording::meeting_of(name) != proto::recording::meeting_of(of)
            });
            json!({})
        }
        "read_change" => sample_change(request["path"].as_str().unwrap_or_default()),
        "preview_undo_turn" => {
            let turn_id = request["turnId"].as_str().unwrap_or_default();
            if turn_id == "n3" {
                json!({
                    "turnId": turn_id,
                    "files": [
                        {"path": "notes/index.md", "action": "restore", "conflict": true, "reason": "file changed after turn"}
                    ],
                    "canUndo": false
                })
            } else {
                json!({
                    "turnId": turn_id,
                    "files": [
                        {"path": "notes/plums.md", "action": "delete", "conflict": false}
                    ],
                    "canUndo": true
                })
            }
        }
        "undo_turn" => {
            let turn_id = request["turnId"].as_str().unwrap_or_default();
            if turn_id == "n3" && request["force"] != true {
                let reply = json!({"id": request["id"], "type": "response", "command": command,
                    "success": false, "error": "notes/index.md is no longer as the bot left it",
                    "code": "changed"});
                return (reply.to_string(), frames);
            }
            let undo_id = if turn_id == "n3" { "k7" } else { "k6" };
            frames.push(record(
                &mut inner,
                bot_id,
                json!({"type": "undone", "undo": undo_id}),
            ));
            json!({"turnId": turn_id, "reverted": 1})
        }
        "undo_change" => {
            // `k7` was written over after the edit: only a forced Undo goes through.
            if request["change"] == "k7" && request["force"] != true {
                let reply = json!({"id": request["id"], "type": "response", "command": command,
                    "success": false, "error": "the file is no longer as the change left it",
                    "code": "changed"});
                return (reply.to_string(), frames);
            }
            frames.push(record(
                &mut inner,
                bot_id,
                json!({"type": "undone", "undo": request["change"]}),
            ));
            json!({})
        }
        other => {
            let made = crate::nav_fixture::answer(&mut inner.data, other, request, &mut frames);
            let made = made.or_else(|| {
                crate::addons_fixture::answer(&mut inner.data, other, request, &mut frames)
            });
            match made {
                Some(Ok(data)) => data,
                Some(Err(why)) => {
                    failure = Some(why);
                    json!({})
                }
                None => crate::settings_sample::answer(other).unwrap_or_else(|| json!({})),
            }
        }
    };
    let reply = match failure {
        Some(why) => json!({"id": request["id"], "type": "response", "command": request["type"],
            "success": false, "error": why}),
        None => json!({"id": request["id"], "type": "response", "command": request["type"],
            "success": true, "data": data}),
    };
    (reply.to_string(), frames)
}
