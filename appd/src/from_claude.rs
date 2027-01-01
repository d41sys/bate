//! The connectors of Claude's own settings on this Mac, for the window to offer: the file of the
//! Claude app and the file of Claude Code. Both are only read, and only when the person asks. What
//! a window is told has the names of the keys an entry holds and never a value of one.

use crate::core::check_connector;
use crate::download::hex;
use proto::connectors::{Connector, Transport};
use ring::digest;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Claude Code keeps the history of every folder in the same file.
const MAX_FILE: u64 = 32 << 20;
const MAX_ENTRIES: usize = 200;
const HIDDEN: &str = "•••";

const APP: &str = "the Claude app";
const CODE: &str = "Claude Code";

/// An entry, as the window is told of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    /// Of what the entry says: an entry that changed since is another one.
    pub id: String,
    /// The name it gets here.
    pub name: String,
    /// Where it was read from, in words.
    pub from: Vec<String>,
    /// How it is reached, with what may be a key left out.
    pub address: String,
    /// The names of its environment or its headers.
    pub keys: Vec<String>,
    pub oauth: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
    /// Why it cannot be added.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub off: Option<String>,
    /// What is added: none when it cannot be.
    #[serde(skip)]
    pub connector: Option<Connector>,
}

/// A file of Claude's that is there and could not be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub from: &'static str,
    pub why: String,
}

/// What both files hold. `signs_in` says whether the server at an address signs its users in:
/// Claude's files do not.
pub fn list(home: &Path, signs_in: impl Fn(&str) -> bool) -> (Vec<Found>, Vec<Problem>) {
    let (mut found, mut problems) = (Vec::new(), Vec::new());
    let app = home.join("Library/Application Support/Claude/claude_desktop_config.json");
    for (from, path) in [(APP, app), (CODE, home.join(".claude.json"))] {
        match read(&path) {
            Ok(Some(file)) => of_file(from, &file, home, &signs_in, &mut found),
            Ok(None) => {}
            Err(why) => problems.push(Problem { from, why }),
        }
    }
    found.truncate(MAX_ENTRIES);
    name_apart(&mut found);
    (found, problems)
}

fn read(path: &PathBuf) -> Result<Option<Map<String, Value>>, String> {
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err("it is not a settings file Bate can read".to_owned());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    // serde's own words quote the file.
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(file)) => Ok(Some(file)),
        _ => Err("it is not written as settings are (JSON)".to_owned()),
    }
}

fn of_file(
    from: &str,
    file: &Map<String, Value>,
    home: &Path,
    signs_in: &impl Fn(&str) -> bool,
    found: &mut Vec<Found>,
) {
    let mut take = |from: String, holder: &Value| {
        for (name, entry) in holder["mcpServers"].as_object().into_iter().flatten() {
            let one = of_entry(name, entry, from.clone(), signs_in);
            match found.iter_mut().find(|f| f.id == one.id) {
                Some(same) => same.from.extend(one.from),
                None => found.push(one),
            }
        }
    };
    take(
        from.to_owned(),
        &serde_json::json!({"mcpServers": file.get("mcpServers")}),
    );
    // `claude mcp add` keeps one for the folder it ran in, unless it is told otherwise.
    for (folder, settings) in file
        .get("projects")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let shown = match Path::new(folder).strip_prefix(home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => folder.clone(),
        };
        take(format!("{from}, for {shown}"), settings);
    }
}

fn of_entry(name: &str, entry: &Value, from: String, signs_in: &impl Fn(&str) -> bool) -> Found {
    let transport = transport(entry);
    // Two files that say the same in other words (`"type": "stdio"`) have one entry.
    let said = match &transport {
        Ok(transport) => serde_json::to_string(transport).unwrap_or_default(),
        Err(_) => entry.to_string(),
    };
    let id = hex(digest::digest(&digest::SHA256, format!("{name}\0{said}").as_bytes()).as_ref());
    let mut found = Found {
        id,
        name: name_of(name),
        from: vec![from],
        address: String::new(),
        keys: Vec::new(),
        oauth: false,
        note: None,
        off: None,
        connector: None,
    };
    let transport = match transport {
        Ok(transport) => transport,
        Err(why) => {
            found.off = Some(why);
            return found;
        }
    };
    let (address, left_out) = shown(&transport);
    found.address = address;
    if left_out {
        found.note = Some(
            "What may be a key is left out here. It is part of the command or the address, which Bate does not keep in the Keychain.",
        );
    }
    let (Transport::Stdio { env: keys, .. } | Transport::Http { headers: keys, .. }) = &transport;
    found.keys = keys.keys().cloned().collect();
    if let Some(name) = from_shell(&transport) {
        found.off = Some(format!(
            "It takes {name} from your shell, which Bate does not read. Add it with New connector and give the value there."
        ));
        return found;
    }
    found.oauth = matches!(&transport, Transport::Http { url, headers } if headers.is_empty() && signs_in(url));
    let connector = Connector {
        name: found.name.clone(),
        enabled: true,
        transport,
        oauth: found.oauth,
        client_id: None,
        signed_in: None,
        tool_filter: None,
    };
    match check_connector(&connector) {
        Ok(()) => found.connector = Some(connector),
        Err(why) => found.off = Some(why),
    }
    found
}

fn transport(entry: &Value) -> Result<Transport, String> {
    let words = |key: &str| -> Result<BTreeMap<String, String>, String> {
        let none = Map::new();
        // An empty one is a list in some files.
        let held = entry[key].as_object().unwrap_or(&none);
        held.iter()
            .map(|(name, value)| match value {
                Value::String(s) => Ok((name.clone(), s.clone())),
                Value::Number(_) | Value::Bool(_) => Ok((name.clone(), value.to_string())),
                _ => Err(format!("Its `{name}` is not text.")),
            })
            .collect()
    };
    let kind = entry["type"].as_str();
    if let Some(command) = entry["command"].as_str().filter(|c| !c.trim().is_empty()) {
        let args = entry["args"].as_array().into_iter().flatten();
        return Ok(Transport::Stdio {
            command: command.to_owned(),
            args: args
                .map(|a| match a {
                    Value::String(s) => Ok(s.clone()),
                    Value::Number(_) | Value::Bool(_) => Ok(a.to_string()),
                    _ => Err("One of its arguments is not text.".to_owned()),
                })
                .collect::<Result<_, _>>()?,
            env: words("env")?,
        });
    }
    let Some(url) = entry["url"].as_str() else {
        return Err("It has no command and no address.".to_owned());
    };
    match kind {
        None | Some("http" | "streamable-http") => Ok(Transport::Http {
            url: url.to_owned(),
            headers: words("headers")?,
        }),
        Some("sse") => Err(
            "Its server speaks SSE, an older way that Bate does not. Look for its newer address, often one that ends in /mcp."
                .to_owned(),
        ),
        Some(_) => Err("It is reached in a way that Bate does not know.".to_owned()),
    }
}

/// A variable of the shell that Claude would fill in (`${NAME}`, `${NAME:-other}`).
fn from_shell(transport: &Transport) -> Option<String> {
    let of = |text: &str| {
        let name = text.split_once("${")?.1.split_once('}')?.0;
        let name = name.split(":-").next()?;
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        (!name.is_empty() && name.bytes().all(plain)).then(|| name.to_owned())
    };
    match transport {
        Transport::Stdio { command, args, env } => {
            (std::iter::once(command).chain(args).chain(env.values())).find_map(|s| of(s))
        }
        Transport::Http { url, headers } => {
            (std::iter::once(url).chain(headers.values())).find_map(|s| of(s))
        }
    }
}

/// Claude's name as a connector's name here.
fn name_of(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        let c = match c {
            'a'..='z' | '0'..='9' | '_' => c,
            _ => '-',
        };
        // `__` stands between a connector and its tool.
        if !(out.ends_with(c) && matches!(c, '-' | '_')) && out.len() < 36 {
            out.push(c);
        }
    }
    match out.trim_matches('-') {
        "" => "connector".to_owned(),
        "bate" => "bate-2".to_owned(),
        name => name.to_owned(),
    }
}

/// Two entries that would get one name here get two.
fn name_apart(found: &mut [Found]) {
    let mut taken: Vec<String> = Vec::new();
    for one in found {
        let name = one.name.clone();
        let mut nth = 1;
        while taken.contains(&one.name) {
            nth += 1;
            one.name = format!("{name}-{nth}");
        }
        taken.push(one.name.clone());
        if let Some(connector) = &mut one.connector {
            connector.name.clone_from(&one.name);
        }
    }
}

fn names_a_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "key",
        "token",
        "secret",
        "pass",
        "auth",
        "credential",
        "cookie",
        "bearer",
        "pwd",
    ]
    .iter()
    .any(|word| name.contains(word))
}

/// An address without who signs in and without what is asked of it.
fn plain_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    let (path, asked) = rest.split_at(end);
    let (host, path) = path.split_at(path.find('/').unwrap_or(path.len()));
    let (user, host) = match host.rsplit_once('@') {
        Some((_, host)) => (format!("{HIDDEN}@"), host),
        None => (String::new(), host),
    };
    let asked = match asked {
        "" => String::new(),
        _ => format!("{}{HIDDEN}", &asked[..1]),
    };
    format!("{scheme}://{user}{host}{path}{asked}")
}

/// A word with letters and digits and nothing else, too long for a name: what a key looks like.
fn looks_like_a_key(word: &str) -> bool {
    word.len() >= 20
        && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && word.bytes().any(|b| b.is_ascii_digit())
        && word.bytes().any(|b| b.is_ascii_alphabetic())
}

fn plain_word(word: &str) -> String {
    let word = plain_url(word);
    let word = proto::safety::redact_tool_secrets(&word).0;
    word.split_inclusive(['/', '=', ':', ',', ' '])
        .map(|part| {
            let bare = part.trim_end_matches(['/', '=', ':', ',', ' ']);
            match looks_like_a_key(bare) {
                true => format!("{HIDDEN}{}", &part[bare.len()..]),
                false => part.to_owned(),
            }
        })
        .collect()
}

/// How it is reached, for the screen, and whether something was left out.
fn shown(transport: &Transport) -> (String, bool) {
    let (text, whole) = match transport {
        Transport::Http { url, .. } => (plain_word(url), url.clone()),
        Transport::Stdio { command, args, .. } => {
            let mut words = vec![command.clone()];
            let mut before = "";
            for arg in args {
                let flag = before.starts_with('-');
                words.push(if flag && names_a_secret(before) && !arg.starts_with('-') {
                    HIDDEN.to_owned()
                } else if flag && matches!(before, "--header" | "-H") {
                    let name = arg.split(':').next().unwrap_or_default();
                    format!("{name}: {HIDDEN}")
                } else {
                    match arg.split_once('=') {
                        Some((name, _)) if names_a_secret(name) => format!("{name}={HIDDEN}"),
                        _ => plain_word(arg),
                    }
                });
                before = arg;
            }
            let whole = (std::iter::once(command).chain(args))
                .cloned()
                .collect::<Vec<_>>();
            (words.join(" "), whole.join(" "))
        }
    };
    let left_out = text != whole;
    (text, left_out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn one(name: &str, entry: Value) -> Found {
        of_entry(name, &entry, APP.to_owned(), &|url| {
            url == "https://signs.example/mcp"
        })
    }

    #[test]
    fn what_may_be_a_key_is_not_shown_and_goes_along_all_the_same() {
        for args in [
            json!(["-y", "pkg", "--api-key", "hunter2"]),
            json!(["--token=hunter2"]),
            json!([
                "mcp-remote",
                "https://x.example/mcp",
                "--header",
                "Authorization: Bearer hunter2"
            ]),
            json!(["postgres://me:hunter2@db.example/one"]),
            json!(["https://x.example/mcp?k=hunter2"]),
            json!(["https://x.example/hunter2hunter2hunter2/mcp"]),
            json!(["ACCESS_TOKEN=hunter2"]),
        ] {
            let found = one("a", json!({"command": "npx", "args": args}));
            assert!(
                !serde_json::to_string(&found).unwrap().contains("hunter2"),
                "{found:?}"
            );
            assert!(found.note.is_some(), "{found:?}");
            let kept = serde_json::to_value(found.connector.unwrap()).unwrap();
            assert_eq!(kept["transport"]["args"], args);
        }
        let plain = one(
            "a",
            json!({"command": "uvx", "args": ["blender-mcp", "--port", 9]}),
        );
        assert_eq!(plain.address, "uvx blender-mcp --port 9");
        assert_eq!(plain.note, None);
    }

    #[test]
    fn an_entry_that_bate_cannot_use_says_why() {
        for (entry, why) in [
            (
                json!({"type": "sse", "url": "https://x.example/sse"}),
                "SSE",
            ),
            (
                json!({"command": "npx", "env": {"K": "${MY_KEY:-none}"}}),
                "MY_KEY from your shell",
            ),
            (json!({"url": "ftp://x"}), "http://"),
            (json!({"args": []}), "no command and no address"),
            (json!("words"), "no command and no address"),
        ] {
            let found = one("a", entry);
            assert!(found.off.as_deref().unwrap().contains(why), "{found:?}");
            assert_eq!(found.connector, None);
        }
    }

    #[test]
    fn a_name_becomes_one_a_connector_may_have() {
        for (name, here) in [
            ("My Files (old)", "my-files-old"),
            ("a__b", "a_b"),
            ("Bate", "bate-2"),
            ("日本", "connector"),
        ] {
            let found = one(name, json!({"url": "https://signs.example/mcp"}));
            assert_eq!(found.name, here);
            assert!(found.oauth && found.connector.is_some());
        }
        let long = one(&"ab-".repeat(40), json!({"command": "x"}));
        assert!(long.connector.is_some(), "{long:?}");
    }
}
