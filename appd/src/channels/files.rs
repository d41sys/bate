//! A file of a bot's on its way to a chat: each chat app's own way of taking one.

use super::*;
use crate::outgoing::Taken;
use std::io::Cursor;

/// How long one file may take: 50 MB over a slow line.
const WAIT: Duration = Duration::from_secs(600);
/// The largest picture that Telegram shows as one.
const TELEGRAM_PHOTO: usize = 10_000_000;

/// The most bytes of a file that go to a chat of `kind`. Telegram's and Discord's are what those
/// take from a bot; Slack takes more, but the file is in memory while it is sent.
pub fn most_bytes(kind: &str) -> u64 {
    match kind {
        "discord" => 20 << 20,
        _ => 50_000_000,
    }
}

/// Where a file goes.
pub struct FileTo {
    pub chat: String,
    pub reply_to: Option<String>,
    /// The same at each try, for the chat app that knows a repeated message by it.
    pub nonce: String,
}

/// Sends the file `load` gives to a chat, off `Core::run`, and posts `Msg::OutboxResult`.
pub fn send_file(
    outbox_id: i64,
    kind: &'static str,
    token: &str,
    to: FileTo,
    load: impl FnOnce() -> Result<Taken, String> + Send + 'static,
    tx: Sender<Msg>,
) {
    let token = token.to_owned();
    SENDING.fetch_add(1, Ordering::SeqCst);
    thread::spawn(move || {
        let result = load()
            .map_err(DeliveryError::permanent)
            .and_then(|file| match kind {
                "telegram" => telegram(&token, &to, &file),
                "discord" => discord(&token, &to, &file),
                "slack" => slack(&token, &to, &file),
                _ => Err(DeliveryError::permanent("it takes no files".into())),
            })
            .map_err(|mut e| {
                e.message = scrub_token(e.message, &token);
                e
            });
        SENDING.fetch_sub(1, Ordering::SeqCst);
        let _ = tx.send(Msg::OutboxResult {
            id: outbox_id,
            result,
        });
    });
}

/// A picture that Telegram shows as one; a moving one is shown when it is sent as a file.
fn is_photo(bytes: &[u8]) -> bool {
    bytes.len() <= TELEGRAM_PHOTO
        && (bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || bytes.starts_with(b"\xff\xd8\xff")
            || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")))
}

/// Posts a form of `fields` and then the file, as `part`. The file's bytes are not copied.
fn post_form(
    request: ureq::RequestBuilder<ureq::typestate::WithBody>,
    fields: &[(String, String)],
    part: &str,
    file: &Taken,
    token: &str,
) -> Result<Value, DeliveryError> {
    let boundary = format!("bate-{}", crate::sys::random_hex(16));
    let mut head = String::new();
    for (name, value) in fields {
        head.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        ));
    }
    let name: String = (file.name.chars())
        .map(|c| {
            if c.is_control() || c == '"' || c == '\\' {
                '_'
            } else {
                c
            }
        })
        .collect();
    head.push_str(&format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{part}\"; filename=\"{name}\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n"
    ));
    let tail = format!("\r\n--{boundary}--\r\n");
    let length = head.len() + file.bytes.len() + tail.len();
    let mut body = Cursor::new(head)
        .chain(file.bytes.as_slice())
        .chain(tail.as_bytes());
    let sent = request
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header("Content-Length", length)
        .send(ureq::SendBody::from_reader(&mut body));
    answer_classed(sent, token)
}

fn telegram(token: &str, to: &FileTo, file: &Taken) -> Result<(), DeliveryError> {
    let agent = agent(WAIT);
    let mut body = thread_message_payload("telegram", &to.chat, "", to.reply_to.as_deref());
    let fields: Vec<(String, String)> = (body.as_object_mut().into_iter().flatten())
        .filter(|(name, _)| *name != "text")
        .map(|(name, value)| {
            let text = value.as_str().map(str::to_owned);
            (name.clone(), text.unwrap_or_else(|| value.to_string()))
        })
        .collect();
    let send = |method: &str, part: &str| {
        let request = agent.post(format!("{}/bot{token}/{method}", api(TELEGRAM)));
        post_form(request, &fields, part, file, token).map(drop)
    };
    if is_photo(&file.bytes) {
        match send("sendPhoto", "photo") {
            // Not a picture it shows, such as a very long one: it goes as a file.
            Err(e) if e.class == FailClass::Permanent => {}
            sent => return sent,
        }
    }
    send("sendDocument", "document")
}

fn discord(token: &str, to: &FileTo, file: &Taken) -> Result<(), DeliveryError> {
    let chat = &to.chat;
    // The chat's id becomes part of the address: digits or nothing.
    if !chat.bytes().all(|b| b.is_ascii_digit()) {
        return Err(DeliveryError::permanent("invalid discord chat id".into()));
    }
    let mut body = thread_message_payload("discord", chat, "", to.reply_to.as_deref());
    body["nonce"] = json!(to.nonce);
    body["enforce_nonce"] = json!(true);
    let request = agent(WAIT)
        .post(format!("{}/channels/{chat}/messages", api(DISCORD)))
        .header("Authorization", format!("Bot {token}"))
        .header("User-Agent", DISCORD_AGENT);
    let fields = [("payload_json".to_owned(), body.to_string())];
    post_form(request, &fields, "files[0]", file, token).map(drop)
}

/// Slack takes the bytes at an address of its own, and shows the file once it is told where.
fn slack(token: &str, to: &FileTo, file: &Taken) -> Result<(), DeliveryError> {
    let (agent, api, token) = (agent(WAIT), slack_api(), slack_tokens(token).0);
    let call = |method: &str, content_type: &str, body: &[u8]| {
        slack_call(&agent, &api, method, token, content_type, body).map_err(|mut e| {
            if e.message.contains("missing_scope") {
                e.message = "the Slack app may not send files yet. In Bate, open this bot's \
                             Channels, copy the manifest into the app at Slack again and install \
                             it again"
                    .into();
            }
            e
        })
    };
    let name = percent(&file.name);
    let asked = format!("filename={name}&length={}", file.bytes.len());
    let place = call("files.getUploadURLExternal", FORM, asked.as_bytes())?;
    let (Some(url), Some(id)) = (place["upload_url"].as_str(), place["file_id"].as_str()) else {
        return Err(DeliveryError::transient("Slack gave no address".into()));
    };
    if !slack_url_allowed(url, SLACK_FILES) {
        return Err(DeliveryError::permanent(
            "Slack gave an address that is not its own".into(),
        ));
    }
    // The address is a secret of its own, so no error names it. What it answers is not JSON.
    let taken = agent
        .post(url)
        .header("Content-Type", "application/octet-stream")
        .send(file.bytes.as_slice())
        .map_err(|_| DeliveryError::transient("no connection to Slack's file server".into()))?;
    if !taken.status().is_success() {
        let message = format!("Slack's file server refused it ({})", taken.status());
        return Err(DeliveryError::transient(message));
    }
    let mut body = json!({"files": [{"id": id, "title": file.name}], "channel_id": to.chat});
    let thread = thread_message_payload("slack", &to.chat, "", to.reply_to.as_deref());
    if let Some(ts) = thread.get("thread_ts") {
        body["thread_ts"] = ts.clone();
    }
    call(
        "files.completeUploadExternal",
        "application/json; charset=utf-8",
        body.to_string().as_bytes(),
    )
    .map(drop)
}

/// `text` as a form's value.
fn percent(text: &str) -> String {
    (text.bytes())
        .map(|b| match b {
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'.' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}
