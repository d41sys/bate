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
        };
        data.transcripts.insert("b1".into(), sample_conversation());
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

/// Appends `entry` to `bot`'s transcript; the frame that tells a window about it.
fn record(inner: &mut Inner, bot: &str, entry: Value) -> Value {
    inner.clock += 1_000;
    let rows = inner.data.transcripts.entry(bot.to_owned()).or_default();
    let seq = rows.last().map_or(0, |r| r["seq"].as_i64().unwrap_or(0)) + 1;
    let at = inner.clock;
    rows.push(json!({"seq": seq, "at": at, "entry": entry.clone()}));
    json!({"type": "transcript", "bot": bot, "conversation": conversation_of(bot),
        "seq": seq, "at": at, "entry": entry})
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
            let reply = answer(&shared, &request);
            shared.write_line(&reply);
            // A prompt makes an entry of its own, as the service writes one.
            if request["type"] == "prompt" {
                let bot = request["bot"].as_str().unwrap_or_default().to_owned();
                let entry =
                    json!({"type": "prompt", "nonce": request["nonce"], "text": request["text"]});
                let frame = record(&mut shared.inner.lock().expect("lock"), &bot, entry);
                shared.write(&frame);
            }
        }
    }
}

/// The reply to one request, and the request kept.
fn answer(shared: &Shared, request: &Value) -> String {
    let mut inner = shared.inner.lock().expect("lock");
    inner.requests.push(request.clone());
    shared.changed.notify_all();
    let bot_id = request["bot"].as_str().unwrap_or_default();
    let data = match request["type"].as_str().unwrap_or_default() {
        "hello" => json!({"protocol": 1}),
        "list_bots" => json!({"bots": inner.data.bots}),
        "list_projects" => json!({"projects": inner.data.projects}),
        "list_conversations" => {
            let at = inner.clock;
            json!({"conversations": [{"id": conversation_of(bot_id), "bot": bot_id, "createdAt": day_start(),
                "touchedAt": at, "title": "Notes about the orchard", "name": "", "pinned": false,
                "archived": false, "busy": false}]})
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
            let rows = match wanted {
                Some(id) if id != here => &none,
                _ => inner.data.transcripts.get(bot_id).unwrap_or(&none),
            };
            // The history is written straight from the transcript: a long one is not copied.
            return format!(
                r#"{{"id":{},"type":"response","command":"open_bot","success":true,"data":{{"bot":{bot},"conversation":{},"history":{},"more":false,"questions":[],"queue":[]}}}}"#,
                request["id"],
                json!(wanted.unwrap_or(&here)),
                serde_json::to_string(rows).expect("rows are JSON"),
            );
        }
        "new_conversation" => json!({"conversation": format!("{}-new", conversation_of(bot_id))}),
        _ => json!({}),
    };
    json!({"id": request["id"], "type": "response", "command": request["type"],
        "success": true, "data": data})
    .to_string()
}
