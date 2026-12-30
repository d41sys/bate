//! The sign-in gate (#1), run by hand: `appd gate chatgpt [model]`. It signs in to ChatGPT the
//! way OpenAI documents for open-source local apps
//! (<https://developers.openai.com/siwc/token-sharing-open-source>), under Bate's own name,
//! sends one request and prints the streamed reply, or the exact refusal. What it prints is
//! meant to be pasted into the issue: no token, code or email is in it.

use crate::chatgpt::{self, Saved, agent, shown, text_of};
use crate::paths;
use crate::sys::{self, now_ms};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Most characters shown of an answer that is not a reply.
const MAX_SHOWN: usize = 2000;
/// Most bytes read from the streamed reply.
const MAX_STREAM: u64 = 4 << 20;

pub fn chatgpt(model: Option<String>) -> io::Result<()> {
    let file = paths::home().join("gate-chatgpt.json");
    match run(model, &file) {
        Ok(()) => {
            println!("result: a streamed reply, through response.completed");
            Ok(())
        }
        Err(why) => {
            println!("result: no reply. {why}");
            println!("(to register Bate anew, delete {})", file.display());
            Err(io::Error::other("the gate did not pass"))
        }
    }
}

// shortcut: the access token is not renewed here; after it ends the gate signs in again. The
// service renews (#8).
fn run(model: Option<String>, file: &Path) -> Result<(), String> {
    let (auth, api) = (chatgpt::auth(), chatgpt::api());
    let old: Option<Saved> = fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let saved = match old {
        Some(saved) if now_ms() < saved.expires_ms => saved,
        old => sign_in(&auth, &api, old.as_ref(), file)?,
    };
    println!("signed in: client {}", saved.client_id);
    let model = match model {
        Some(model) => model,
        None => chatgpt::models(&api, &saved.access_token)?.remove(0).0,
    };
    println!("model: {model}");
    reply(&api, &saved.access_token, &model)
}

fn browser_with(env_val: Option<OsString>, is_debug: bool) -> OsString {
    if is_debug && let Some(browser) = env_val.filter(|b| !b.is_empty()) {
        browser
    } else {
        OsString::from("/usr/bin/open")
    }
}

fn browser() -> OsString {
    #[cfg(debug_assertions)]
    let env_val = std::env::var_os("BATE_GATE_BROWSER");
    #[cfg(not(debug_assertions))]
    let env_val = None;
    browser_with(env_val, cfg!(debug_assertions))
}

/// The browser's part: registration the first time, then the user's consent; back comes a
/// code, which is traded for tokens.
fn sign_in(auth: &str, api: &str, old: Option<&Saved>, file: &Path) -> Result<Saved, String> {
    let (pending, address) = chatgpt::begin(auth, api, old, false, false)?;
    println!("Sign in to ChatGPT in the browser. If none opened, open this address:\n{address}");
    println!(
        "(Should the browser show an error and not come back: Ctrl-C, and note what it shows.)"
    );
    let child = {
        let _spawning = sys::SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        Command::new(browser())
            .arg(&address)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    if let Ok(mut child) = child {
        let _ = child.wait();
    }
    let saved = chatgpt::finish(pending, |saved| save(file, saved)).map_err(|r| r.said)?;
    save(file, &saved)?;
    Ok(saved)
}

fn save(file: &Path, saved: &Saved) -> Result<(), String> {
    let write = || -> io::Result<()> {
        let dir = file
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let file_name = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| io::Error::other("invalid file name"))?;
        sys::create_private_dir(dir)?;
        let bytes = serde_json::to_vec_pretty(saved)?;
        // Whole or not at all: written to a random temporary file in `dir`, then renamed over.
        proto::dir::Dir::open(dir)?.put(file_name, &bytes, Some(0o600))
    };
    write().map_err(|e| format!("cannot write {}: {e}", file.display()))
}

/// One request; prints the reply as it streams.
fn reply(api: &str, access_token: &str, model: &str) -> Result<(), String> {
    let url = format!("{api}/responses");
    let ask = json!({
        "model": model,
        "input": [{"role": "user", "content": "Say exactly: Hello, world!"}],
        "store": false,
        "stream": true,
    });
    let response = agent()
        .post(&url)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("Content-Type", "application/json")
        .send(ask.to_string().as_bytes())
        .map_err(|e| format!("cannot reach {url}: {e}"))?;
    if response.status() != 200 {
        let (status, text) = text_of(response);
        return Err(format!(
            "{url} refused the request ({status}):\n{}",
            shown(&text)
        ));
    }
    print!("reply: ");
    // What came that was no event, should nothing else come: an answer that is no stream.
    let mut other = String::new();
    for line in BufReader::new(response.into_body().into_reader().take(MAX_STREAM)).lines() {
        let line = line.map_err(|e| format!("the stream broke: {e}"))?;
        let data = line.strip_prefix("data:").map(str::trim);
        let Some(event) = data.and_then(|data| serde_json::from_str::<Value>(data).ok()) else {
            if data.is_none() && !line.starts_with("event:") && other.len() < MAX_SHOWN {
                other.push_str(&line);
            }
            continue;
        };
        match event["type"].as_str().unwrap_or("") {
            "response.output_text.delta" => {
                print!("{}", event["delta"].as_str().unwrap_or(""));
                let _ = io::stdout().flush();
            }
            "response.completed" => {
                println!("\n[response.completed]");
                return Ok(());
            }
            "response.failed" | "response.incomplete" | "error" => {
                println!();
                return Err(format!(
                    "refused after the stream began:\n{}",
                    shown(&event.to_string())
                ));
            }
            _ => {}
        }
    }
    println!();
    Err(format!(
        "the stream ended without response.completed. It also said:\n{}",
        shown(&other)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn browser_override_applies_only_in_debug_builds() {
        let custom = Some(OsString::from("/usr/bin/true"));
        assert_eq!(
            browser_with(custom.clone(), true),
            OsString::from("/usr/bin/true")
        );
        assert_eq!(browser_with(custom, false), OsString::from("/usr/bin/open"));
        assert_eq!(
            browser_with(Some(OsString::new()), true),
            OsString::from("/usr/bin/open")
        );
        assert_eq!(browser_with(None, true), OsString::from("/usr/bin/open"));
        assert_eq!(browser_with(None, false), OsString::from("/usr/bin/open"));
    }

    #[test]
    fn save_writes_atomically_with_owner_only_permissions() {
        let dir = TempDir(std::env::temp_dir().join(format!(
            "appd-gate-unit-{}-{}",
            std::process::id(),
            sys::random_hex(4)
        )));
        let file = dir.0.join("gate-chatgpt.json");
        let saved = Saved {
            host_id: "urn:uuid:test".into(),
            client_id: "client-1".into(),
            access_token: "token-1".into(),
            refresh_token: "refresh-1".into(),
            expires_ms: 42,
        };
        save(&file, &saved).unwrap();

        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let parsed: Saved = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(parsed.host_id, "urn:uuid:test");
        assert_eq!(parsed.client_id, "client-1");
        assert_eq!(parsed.access_token, "token-1");
        assert_eq!(parsed.refresh_token, "refresh-1");
        assert_eq!(parsed.expires_ms, 42);
        assert!(!file.with_extension("new").exists());

        let updated = Saved {
            client_id: "client-2".into(),
            ..saved
        };
        save(&file, &updated).unwrap();
        let entries: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![OsString::from("gate-chatgpt.json")]);
        let parsed: Saved = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(parsed.client_id, "client-2");
    }
}
