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
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::times::Fixed;

/// How long a test waits for a request before it says it never came: a safety for a test that
/// would otherwise hang, not a time anything depends on.
const PATIENCE: Duration = Duration::from_secs(30);

/// When the first entry of a made-up transcript was written, in Unix milliseconds: the morning
/// of the day `app::picture_now` is in.
pub fn day_start() -> i64 {
    Fixed(0).ms(2026, 11, 30, 9, 30)
}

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
    /// Items `list_attention` says besides the ones the bots' own questions and turns make.
    pub more_attention: Vec<Value>,
    /// The models `list_models` says.
    pub models: Vec<String>,
}

impl Data {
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
                json!({"id": "p1", "name": "Orchard", "folder": "orchard", "bots": ["b1", "b2", "b3"]}),
                json!({"id": "p2", "name": "Harbor", "folder": "harbor", "bots": ["b4"]}),
            ],
            transcripts: HashMap::new(),
            models: vec!["model-one".into(), "model-two".into(), "model-three".into()],
            ..Data::default()
        };
        data.transcripts.insert("b1".into(), sample_conversation());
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

/// `entries` as rows from `at` on: each 4 s after the one before.
fn numbered(entries: Vec<Value>, at: i64) -> Vec<Value> {
    entries
        .into_iter()
        .enumerate()
        .map(|(n, entry)| json!({"seq": n as i64 + 1, "at": at + 4_000 * n as i64, "entry": entry}))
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
    rows
}

struct Inner {
    data: Data,
    requests: Vec<Value>,
    /// The next number of an entry pushed into a transcript.
    clock: i64,
    stopping: bool,
    /// The files on their way: the id of an upload, and the name it was given.
    uploads: HashMap<String, String>,
}

struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
    /// The window's end of the connection, once there is one.
    stream: Mutex<Option<UnixStream>>,
}

impl Shared {
    fn write(&self, frame: &Value) {
        self.write_line(&frame.to_string());
    }

    fn write_line(&self, line: &str) {
        if let Some(stream) = self.stream.lock().expect("stream lock").as_mut() {
            let _ = stream.write_all(line.as_bytes());
            let _ = stream.write_all(b"\n");
        }
    }
}

/// A folder in the system's temporary files that is removed when it is dropped.
struct Folder(PathBuf);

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
        let folder =
            Folder(std::env::temp_dir().join(format!("native-fixture-{}-{n}", std::process::id())));
        std::fs::create_dir_all(&folder.0).expect("a folder for the socket");
        let socket = folder.0.join("service.sock");
        let listener = UnixListener::bind(&socket).expect("the socket");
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
            }),
            changed: Condvar::new(),
            stream: Mutex::new(None),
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
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.shared.inner.lock().expect("lock").stopping = true;
        if let Some(stream) = self.shared.stream.lock().expect("lock").take() {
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
fn talks_of<'a>(data: &'a mut Data, bot: &str, at: i64) -> &'a mut Vec<Value> {
    data.talks.entry(bot.to_owned()).or_insert_with(|| {
        vec![
            json!({"id": conversation_of(bot), "bot": bot, "createdAt": day_start(),
            "touchedAt": at, "title": "Notes about the orchard", "name": "", "pinned": false,
            "archived": false, "busy": false}),
        ]
    })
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

fn serve(listener: UnixListener, shared: Arc<Shared>) {
    for connection in listener.incoming() {
        if shared.inner.lock().expect("lock").stopping {
            return;
        }
        let Ok(stream) = connection else { continue };
        let Ok(reader) = stream.try_clone() else {
            continue;
        };
        *shared.stream.lock().expect("lock") = Some(stream);
        shared.write(&json!({"type": "hello", "app": "appd", "protocols": [1], "pid": 1}));
        for line in BufReader::new(reader).lines() {
            let Ok(line) = line else { break };
            let Ok(request) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let (reply, frames) = answer(&shared, &request);
            shared.write_line(&reply);
            for frame in frames {
                shared.write(&frame);
            }
        }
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
    let data = match request["type"].as_str().unwrap_or_default() {
        "hello" => json!({"protocol": 1}),
        "list_bots" => json!({"bots": inner.data.bots}),
        "list_projects" => json!({"projects": inner.data.projects}),
        "list_conversations" => {
            let at = inner.clock;
            let listed = inner.data.talks.get(bot_id).cloned().unwrap_or_else(|| {
                vec![json!({"id": conversation_of(bot_id), "bot": bot_id, "createdAt": day_start(),
                    "touchedAt": at, "title": "Notes about the orchard", "name": "", "pinned": false,
                    "archived": false, "busy": false})]
            });
            json!({"conversations": listed, "current": conversation_of(bot_id)})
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
            // The history is written straight from the transcript: a long one is not copied.
            let reply = format!(
                r#"{{"id":{},"type":"response","command":"open_bot","success":true,"data":{{"bot":{bot},"conversation":{},"history":{},"more":false,"questions":{},"queue":{}}}}}"#,
                request["id"],
                json!(wanted.unwrap_or(&here)),
                serde_json::to_string(rows).expect("rows are JSON"),
                json!(questions),
                json!(queue),
            );
            return (reply, frames);
        }
        "new_conversation" => json!({"conversation": format!("{}-new", conversation_of(bot_id))}),
        "prompt" => {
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
                let entry =
                    json!({"type": "prompt", "nonce": request["nonce"], "text": request["text"]});
                frames.push(record(&mut inner, bot_id, entry));
                json!({})
            }
        }
        "steer" => {
            let entry = json!({"type": "steered", "text": request["text"]});
            frames.push(record(&mut inner, bot_id, entry));
            json!({})
        }
        "list_queue" => json!({"queue": inner.data.queue.get(bot_id).cloned().unwrap_or_default()}),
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
        "set_model" => {
            if let Some(bot) = inner.data.bots.iter_mut().find(|b| b["id"] == bot_id)
                && let Some(fields) = bot.as_object_mut()
            {
                fields.remove("model");
                fields.remove("effort");
                if request["model"].as_str().is_some_and(|m| !m.is_empty()) {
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
        "export_chat" => {
            let here = conversation_of(bot_id);
            let id = request["conversation"].as_str().unwrap_or(&here);
            json!({"path": format!("/exports/{id}.md")})
        }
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
                    json!({"path": format!("/attachments/{name}")})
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
        _ => json!({}),
    };
    let reply = match failure {
        Some(why) => json!({"id": request["id"], "type": "response", "command": request["type"],
            "success": false, "error": why}),
        None => json!({"id": request["id"], "type": "response", "command": request["type"],
            "success": true, "data": data}),
    };
    (reply.to_string(), frames)
}
