//! What the made-up service answers to what the machine side of the window asks (`get_chatgpt`,
//! `get_provider`, `quick_context`, `quick_shot`, `new_conversation`): a small world in which a
//! person can be signed out, set a model server, and ask through Quick Ask. Nothing here is the
//! service.

use crate::fixture::{Fixture, Reply};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// What the made-up service keeps of the person's sign-in and model server, for a test to read.
#[derive(Clone)]
pub struct Machine {
    signed_in: Arc<AtomicBool>,
    server: Arc<Mutex<Option<String>>>,
}

impl Machine {
    /// ChatGPT is signed in to (the browser finished): the service says so with `chatgpt_changed`.
    pub fn sign_in(&self, service: &Fixture) {
        self.signed_in.store(true, Ordering::SeqCst);
        service.send(json!({"type": "chatgpt_changed"}));
    }

    /// The sign-in failed in the browser, and the service says why.
    pub fn sign_in_failed(&self, service: &Fixture, why: &str) {
        service.send(json!({"type": "chatgpt_changed", "error": why}));
    }

    /// The model server's address as it was saved.
    pub fn server(&self) -> Option<String> {
        self.server
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// The text Quick Ask finds selected in the front app.
pub const SELECTED: &str = "Late blue plums keep their shape in the pan.\nThey are firm.";

/// The picture Quick Ask takes, in the bot's folder.
pub const SHOT: &str = "attachments/screen.png";

/// Has the service answer what the machine side of the window asks: whether a model can be
/// reached (`signed_in` says whether ChatGPT is signed in to), what Quick Ask finds (selected text
/// and two windows to take a picture of), the picture it takes, and a new conversation, which is
/// the bot's own empty one (the made-up service has one conversation to a bot).
pub fn install(service: &Fixture, signed_in: bool) -> Machine {
    let machine = Machine {
        signed_in: Arc::new(AtomicBool::new(signed_in)),
        server: Arc::new(Mutex::new(None)),
    };
    let flag = Arc::clone(&machine.signed_in);
    service.answer_with(
        "get_chatgpt",
        move |_, _| json!({"signedIn": flag.load(Ordering::SeqCst)}),
    );
    let has_key = Arc::new(AtomicBool::new(false));
    let (server, keyed) = (Arc::clone(&machine.server), Arc::clone(&has_key));
    service.answer_with("get_provider", move |_, _| {
        let url = server.lock().unwrap_or_else(|e| e.into_inner()).clone();
        json!({"url": url, "hasKey": keyed.load(Ordering::SeqCst), "fromEnv": false})
    });
    let server = Arc::clone(&machine.server);
    service.answer_with("set_provider", move |_, request| {
        let url = request["url"].as_str().filter(|u| !u.is_empty());
        let key = request["key"].as_str().is_some_and(|k| !k.is_empty());
        has_key.store(url.is_some() && key, Ordering::SeqCst);
        *server.lock().unwrap_or_else(|e| e.into_inner()) = url.map(str::to_owned);
        json!({})
    });
    // Without a model, the models of the key; with one, the key was tried with it.
    service.answer_with("check_provider", |_, request| {
        if request.get("model").is_some() {
            return json!({});
        }
        json!({"models": [
            {"id": "claude-opus-made-up", "name": "Claude Opus"},
            {"id": "claude-sonnet-made-up", "name": "Claude Sonnet"},
            {"id": "claude-haiku-made-up", "name": "Claude Haiku"},
        ], "preferred": "claude-sonnet-made-up"})
    });
    // Quick Ask's settings change as they are set, and the service says so.
    let kept = Arc::new(Mutex::new(
        json!({"shortcut": "Ctrl+Alt+Space", "selection": true, "screenshot": true}),
    ));
    let read = Arc::clone(&kept);
    service.answer_with("get_quick_ask", move |_, _| {
        read.lock().unwrap_or_else(|e| e.into_inner()).clone()
    });
    service.answer_with("set_quick_ask", move |_, request| {
        let mut now = kept.lock().unwrap_or_else(|e| e.into_inner());
        for field in ["shortcut", "selection", "screenshot"] {
            if let Some(value) = request.get(field) {
                let cleared = value.as_str().is_some_and(str::is_empty);
                now[field] = if cleared { json!(null) } else { value.clone() };
            }
        }
        Reply {
            data: now.clone(),
            then: vec![json!({"type": "quick_ask_changed"})],
        }
    });
    // The Shortcuts folder changes as set, and the service says so.
    let folder = Arc::new(Mutex::new(json!({"shortcutsFolder": null})));
    let read = Arc::clone(&folder);
    service.answer_with("get_shortcuts_folder", move |_, _| {
        read.lock().unwrap_or_else(|e| e.into_inner()).clone()
    });
    service.answer_with("set_shortcuts_folder", move |_, request| {
        let mut now = folder.lock().unwrap_or_else(|e| e.into_inner());
        let text = request["shortcutsFolder"].as_str().unwrap_or("");
        now["shortcutsFolder"] = if text.is_empty() {
            json!(null)
        } else {
            json!(text)
        };
        Reply {
            data: now.clone(),
            then: vec![json!({"type": "shortcuts_folder_changed"})],
        }
    });
    // Notification policy changes as set, and the service broadcasts `notifications_changed`.
    let notify_policy = Arc::new(Mutex::new(json!({
        "level": "approvals_only",
        "quietStart": "22:00",
        "quietEnd": "08:00",
        "snoozeUntilMs": 0,
        "done": "long"
    })));
    let read_notify = Arc::clone(&notify_policy);
    service.answer_with("get_notifications", move |_, _| {
        read_notify
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    });
    service.answer_with("set_notifications", move |_, request| {
        let mut now = notify_policy.lock().unwrap_or_else(|e| e.into_inner());
        for field in ["level", "quietStart", "quietEnd", "snoozeUntilMs", "done"] {
            if let Some(value) = request.get(field) {
                now[field] = value.clone();
            }
        }
        Reply {
            data: now.clone(),
            then: vec![json!({"type": "notifications_changed"})],
        }
    });
    service.answer(
        "quick_context",
        json!({"quote": SELECTED, "field": 7, "quoteError": null,
            "windows": [{"id": 41, "app": "Notes", "title": "Jam"}, {"id": 42, "app": "Safari", "title": ""}],
            "windowsError": null}),
    );
    service.answer("quick_shot", json!({"path": SHOT}));
    service.answer("quick_replace", json!({}));
    service.answer_with("new_conversation", |data, request| {
        let bot = request["bot"].as_str().unwrap_or_default().to_owned();
        data.transcripts.insert(bot.clone(), Vec::new());
        Reply {
            data: json!({"conversation": format!("c-{bot}")}),
            then: vec![json!({"type": "conversations_changed", "bot": bot})],
        }
    });
    machine
}

/// What the bot answers to a question asked through Quick Ask in a picture.
pub const REPLY: &str = "Use the **late blue plums**: they hold their shape in the pan.";

/// The notes of a made-up meeting.
pub const NOTES: &str = "**Summary.** The garden opens in spring.\n\n- Decided (4:10): the gate opens at nine.\n- Anna calls the builder by Monday (7:32).";

/// Has the bot answer every prompt with `reply` (Markdown), in one turn that ends as it should.
pub fn reply_to_prompts(service: &Fixture, reply: &'static str) {
    service.answer_with("prompt", move |data, request| {
        let bot = request["bot"].as_str().unwrap_or_default().to_owned();
        let rows = data.transcripts.entry(bot.clone()).or_default();
        let mut frames = Vec::new();
        let entries = [
            json!({"type": "prompt", "nonce": request["nonce"], "text": request["text"], "own": true}),
            json!({"type": "turn_start", "nonce": request["nonce"]}),
            json!({"type": "text", "delta": reply}),
            json!({"type": "turn_end", "reason": "done"}),
        ];
        for entry in entries {
            let seq = rows.last().map_or(0, |r| r["seq"].as_i64().unwrap_or(0)) + 1;
            let at = crate::app::picture_now() + seq * 1_000;
            rows.push(json!({"seq": seq, "at": at, "entry": entry.clone()}));
            frames.push(
                json!({"type": "transcript", "bot": bot, "conversation": format!("c-{bot}"),
                "seq": seq, "at": at, "entry": entry}),
            );
        }
        Reply {
            data: json!({}),
            then: frames,
        }
    });
}
