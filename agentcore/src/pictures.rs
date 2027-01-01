//! Pictures the bot makes (PROTOCOL.md, Pictures the bot makes): asked of a model server, and
//! kept in the bot's own folder whoever made them.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use proto::pictures::{DIR, MAX_BYTES, MAX_SIDE};
use proto::{Tokens, deadlines};
use serde_json::{Map, Value, json};

/// Said to a bot that could make pictures if the person named a model for it.
pub const NO_MODEL_SYSTEM: &str = "\n\nYou cannot make pictures yet: no picture model is named for \
    the model server you run on. When the user asks for a picture, say that, and that they name \
    one in Settings, Models, as the model server's picture model. Do not draw one by other means \
    unless they ask for that.";

/// The most pictures one call may be given to work from.
const MAX_SOURCES: usize = 4;
const MAX_PROMPT: usize = 32_000;
/// The most of a server's own words about a failure that is passed on, in characters.
const MAX_WHY: usize = 300;
const POLL: Duration = Duration::from_millis(100);

const TOO_LARGE: &str = "The picture is larger than 20 MB, so it was not kept.";
const NO_PICTURE: &str =
    "What came back is not a PNG, JPEG or WebP picture that can be shown, so it was not kept.";

/// What a call of `make_picture` asks for.
#[derive(Debug)]
pub struct Wish {
    pub prompt: String,
    pub size: Option<String>,
    /// The files to work from; empty for a new picture.
    pub from: Vec<String>,
}

impl Wish {
    pub fn of(args: &Map<String, Value>) -> Result<Wish, String> {
        let prompt = (args.get("prompt").and_then(Value::as_str))
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .ok_or("`prompt` must say what the picture shows")?;
        if prompt.chars().count() > MAX_PROMPT {
            return Err(format!("`prompt` takes at most {MAX_PROMPT} characters"));
        }
        let size = match args.get("size").filter(|s| !s.is_null()) {
            None => None,
            Some(size) => Some(
                (size.as_str())
                    .filter(|s| is_size(s))
                    .ok_or("`size` must be `<width>x<height>` in pixels, such as `1024x1024`")?
                    .to_owned(),
            ),
        };
        let from = match args.get("from").filter(|f| !f.is_null()) {
            None => Vec::new(),
            Some(files) => (files.as_array())
                .and_then(|f| f.iter().map(|f| f.as_str().map(str::to_owned)).collect())
                .ok_or("`from` must be a list of files")?,
        };
        if from.len() > MAX_SOURCES {
            return Err(format!("`from` takes at most {MAX_SOURCES} files"));
        }
        Ok(Wish {
            prompt: prompt.to_owned(),
            size,
            from,
        })
    }
}

fn is_size(size: &str) -> bool {
    let side = |s: &str| {
        (s.bytes().all(|b| b.is_ascii_digit()))
            && s.parse().is_ok_and(|n: u32| (1..=MAX_SIDE).contains(&n))
    };
    size.split_once('x')
        .is_some_and(|(w, h)| side(w) && side(h))
}

/// The bytes of the picture at `path`, which the bot may read, to work from.
pub fn source(work: &Path, path: &str) -> Result<Vec<u8>, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let at = crate::tools::checked_path(work, path, false)?;
    let failed = |e: std::io::Error| format!("{path}: {e}");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK) // a pipe with no writer must not hold the turn
        .open(&at)
        .map_err(failed)?;
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(format!("{path} is not a file"));
    }
    let mut bytes = Vec::new();
    (file.take(MAX_BYTES as u64 + 1))
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() > MAX_BYTES {
        return Err(format!("{path} is larger than 20 MB"));
    }
    if proto::pictures::kind(&bytes).is_none() {
        return Err(format!("{path} is not a PNG, JPEG or WebP picture"));
    }
    Ok(bytes)
}

/// A picture that was kept.
pub struct Kept {
    /// Its path in the bot's folder.
    pub path: String,
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

/// Keeps the picture whose base64 is `data` as a new file in the folder `pictures` of the bot's
/// own folder `dir`. An error is one sentence, and then there is no file.
pub fn keep(dir: &Path, data: &str) -> Result<Kept, String> {
    if data.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(TOO_LARGE.into());
    }
    let bytes = proto::base64::decode(data).ok_or(NO_PICTURE)?;
    if bytes.len() > MAX_BYTES {
        return Err(TOO_LARGE.into());
    }
    let (mime, ending) = proto::pictures::kind(&bytes).ok_or(NO_PICTURE)?;
    let (width, height) = crate::tools::image_dimensions(mime, &bytes)
        .filter(|(w, h)| (1..=MAX_SIDE).contains(w) && (1..=MAX_SIDE).contains(h))
        .ok_or(NO_PICTURE)?;
    // Nothing of what was asked for is in the name: it may hold what the person keeps secret.
    let name = format!(
        "picture-{}-{}.{ending}",
        proto::memory::today_utc_iso(),
        &crate::turn::new_session_nonce()[..8]
    );
    let write = || -> std::io::Result<()> {
        let folder = proto::dir::Dir::open(dir)?.subdir(DIR, true)?;
        // A new file, so nothing that is there is written over, and no link is followed.
        let mut file = folder.create(&name)?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .inspect_err(|_| {
                let _ = folder.remove(&name);
            })
    };
    write().map_err(|e| format!("The picture was made but could not be saved: {e}."))?;
    Ok(Kept {
        path: format!("{DIR}/{name}"),
        mime,
        width,
        height,
        bytes: bytes.len() as u64,
    })
}

/// A server's answer: the base64 of a picture, or why there is none, and what it says it used.
pub struct Answer {
    pub picture: Result<String, String>,
    pub usage: Option<Tokens>,
}

/// Asks the model server at `base` for a picture: a new one, or with `sources` one made from
/// them. An error is one sentence and holds no key.
pub fn ask(
    base: &str,
    key: Option<&str>,
    model: &str,
    wish: &Wish,
    sources: &[Vec<u8>],
    abort: &AtomicBool,
) -> Result<Answer, String> {
    let base = base.trim_end_matches('/');
    let mut fields = vec![("model", model), ("prompt", wish.prompt.as_str())];
    if let Some(size) = &wish.size {
        fields.push(("size", size));
    }
    // OpenAI's own models always answer so and refuse the field; others answer with a link.
    if !model.contains("gpt-image") {
        fields.push(("response_format", "b64_json"));
    }
    let (url, content, body) = if sources.is_empty() {
        let body: Map<String, Value> = (fields.into_iter())
            .map(|(name, value)| (name.to_owned(), json!(value)))
            .collect();
        let body = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
        let url = format!("{base}/images/generations");
        (url, "application/json".to_owned(), body)
    } else {
        let (content, body) = form(&fields, sources);
        (format!("{base}/images/edits"), content, body)
    };
    let (tx, answer) = mpsc::channel();
    let bearer = key.map(|key| format!("Bearer {key}"));
    // On its own thread: a picture takes minutes, and a stop must not wait for it.
    std::thread::spawn(move || {
        let _ = tx.send(post(&url, bearer, &content, &body));
    });
    let answer = loop {
        match answer.recv_timeout(POLL) {
            Ok(answer) => break answer,
            Err(RecvTimeoutError::Timeout) if abort.load(Ordering::SeqCst) => {
                return Err("Aborted by the user".into());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("The request for the picture stopped.".into());
            }
        }
    };
    answer.map_err(|why| match key.filter(|k| !k.is_empty()) {
        Some(key) => why.replace(key, "[redacted]"),
        None => why,
    })
}

fn post(url: &str, bearer: Option<String>, content: &str, body: &[u8]) -> Result<Answer, String> {
    let most = deadlines::PICTURE.get();
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(most))
        // A redirect is not followed: it would take the server's key along.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build();
    let mut request = ureq::Agent::new_with_config(config)
        .post(url)
        .header("Content-Type", content)
        .header("User-Agent", "bate-agentcore/0.1");
    if let Some(bearer) = bearer {
        request = request.header("Authorization", bearer);
    }
    let failed = |e: String| format!("The model server gave no picture: {e}.");
    let response = request.send(body).map_err(|e| match e {
        ureq::Error::Timeout(_) => failed(format!("it did not answer within {most:?}")),
        e => failed(e.to_string()),
    })?;
    let status = response.status();
    let mut text = Vec::new();
    // Base64 takes a third more; the rest is for what goes around it.
    let cap = (MAX_BYTES / 3 * 4 + (1 << 20)) as u64;
    (response.into_body().into_reader().take(cap + 1))
        .read_to_end(&mut text)
        .map_err(|e| failed(e.to_string()))?;
    if !status.is_success() {
        let said = said(&text);
        return Err(match status.as_u16() {
            300..=399 => failed(format!(
                "it answered {status}, a redirect, which Bate does not follow"
            )),
            // What the server's own rules do not allow comes as one of these.
            400 | 403 | 422 => format!("The model server refused to make the picture: {said}"),
            _ => failed(format!("it answered {status}: {said}")),
        });
    }
    if text.len() as u64 > cap {
        return Err(TOO_LARGE.into());
    }
    let answer: Value = serde_json::from_slice(&text)
        .map_err(|_| failed("what it answered cannot be read".into()))?;
    drop(text);
    let usage = crate::model::tokens(&answer["usage"], "input_tokens", "output_tokens");
    let first = &answer["data"][0];
    let picture = match (first["b64_json"].as_str(), first["url"].as_str()) {
        (Some(data), _) => Ok(data.to_owned()),
        (None, Some(_)) => Err(failed(
            "it sent a link to one in place of the picture, which Bate does not open".into(),
        )),
        (None, None) => Err(failed("there is none in its answer".into())),
    };
    Ok(Answer { picture, usage })
}

/// A server's own words about a failure: one line, cut short. They are data.
fn said(body: &[u8]) -> String {
    let parsed: Option<Value> = serde_json::from_slice(body).ok();
    let message = parsed.as_ref().and_then(|v| {
        [
            &v["error"]["message"],
            &v["error"],
            &v["message"],
            &v["detail"],
        ]
        .into_iter()
        .find_map(Value::as_str)
        .map(str::to_owned)
    });
    let text = message
        .unwrap_or_else(|| String::from_utf8_lossy(&body[..body.len().min(4096)]).into_owned());
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match (line.is_empty(), line.chars().count() > MAX_WHY) {
        (true, _) => "it did not say why".into(),
        (_, true) => line.chars().take(MAX_WHY).chain(['…']).collect(),
        _ => line,
    }
}

/// `fields` and the pictures `sources` as a form with files: its content type and body.
fn form(fields: &[(&str, &str)], sources: &[Vec<u8>]) -> (String, Vec<u8>) {
    let mark = format!("bate-{}", crate::turn::new_session_nonce());
    let mut body = Vec::with_capacity(sources.iter().map(Vec::len).sum::<usize>() + 4096);
    for (name, value) in fields {
        let head = format!("--{mark}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n");
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    }
    // One is sent by the name every server knows.
    let name = if sources.len() == 1 {
        "image"
    } else {
        "image[]"
    };
    for (i, source) in sources.iter().enumerate() {
        let (mime, ending) = proto::pictures::kind(source).expect("checked by `source`");
        let head = format!(
            "--{mark}\r\nContent-Disposition: form-data; name=\"{name}\"; \
             filename=\"picture-{i}.{ending}\"\r\nContent-Type: {mime}\r\n\r\n"
        );
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(source);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{mark}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={mark}"), body)
}
