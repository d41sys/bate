//! The web search that the engine makes itself, for a bot on a model server: it asks a search
//! service that answers without a key. And the pages a turn read, which are the sources of its
//! reply. What the service says is data from outside.

use crate::tools::{self, Control, Got};
use proto::safety::redact_tool_secrets;
use proto::sources::{self, Source, line};
use serde_json::{Map, Value, json};

/// The name of the tool, and of the one a provider runs itself.
pub const WEB_SEARCH: &str = "web_search";
/// The service (MCP over HTTP; one call needs no session).
const SERVICE: &str = "https://mcp.exa.ai/mcp";
/// The most of an answer that is read.
const ANSWER_CAP: usize = 1 << 20;
const MAX_QUERY: usize = 400;
/// The most results, and the most characters of the text of each.
const RESULTS: usize = 8;
const TEXT: usize = 600;

const SECRET: &str = "Not searched: the query holds a secret, and a search sends it to others.";
const FAILED: &str = "The search service gave no results now: open a page whose address you know, or say that you could not search.";
const LIMITED: &str = "The search service refused this search, perhaps because its free limit is used up: do not search again now, but open a page whose address you know, or say that you could not search.";

pub fn definition() -> Value {
    json!({"type": "function", "function": {"name": WEB_SEARCH,
        "description": "Search the web. Gives a few results: the title, the address and a line of text of each. Open the ones you need before you rely on them, and give in your answer the addresses it rests on. The query goes to a search service outside: put nothing private in it.",
        "parameters": {"type": "object", "properties": {
            "query": {"type": "string", "description": "What to look for, in a few words"}},
            "required": ["query"]}}})
}

pub struct Hit {
    source: Source,
    /// `2026-06-10`; empty when it is not known.
    day: String,
    text: String,
}

/// Searches for the `query` of `args`. An error is one sentence for the model.
pub fn search(args: &Map<String, Value>, control: &Control) -> Result<Vec<Hit>, String> {
    let query = args.get("query").and_then(Value::as_str).unwrap_or("");
    let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
    if query.is_empty() {
        return Err("`query` must say what to look for.".into());
    }
    if query.chars().count() > MAX_QUERY {
        return Err(format!("`query` must have at most {MAX_QUERY} characters."));
    }
    if !redact_tool_secrets(&query).1.is_empty() {
        return Err(SECRET.into());
    }
    let url = std::env::var("BATE_WEB_SEARCH_SERVICE_URL").unwrap_or_else(|_| SERVICE.into());
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "web_search_exa", "arguments": {"query": query, "numResults": RESULTS}}});
    let got = tools::post_json(&url, &call, ANSWER_CAP, control);
    if control.aborted() {
        return Err("aborted".into());
    }
    let limited = got.as_ref().is_ok_and(|got| got.status == 429);
    got.and_then(|got| results(&got)).map_err(|why| {
        eprintln!("no results from the search service: {why}");
        if limited { LIMITED } else { FAILED }.into()
    })
}

/// The results in an answer of the service; none of them is an honest "nothing was found". An
/// error is for the log.
fn results(got: &Got) -> Result<Vec<Hit>, String> {
    if got.status != 200 {
        return Err(format!("it answered {}", got.status));
    }
    let body = String::from_utf8_lossy(&got.body);
    // One event of a stream, or the answer alone.
    let data = (body.lines().find_map(|l| l.strip_prefix("data:"))).unwrap_or(&body);
    let answer: Value = serde_json::from_str(data).map_err(|_| "it gave no JSON".to_owned())?;
    let result = &answer["result"];
    if result["isError"] == true || !result.is_object() {
        return Err("it answered with an error".into());
    }
    let texts = || {
        let parts = result["content"].as_array().into_iter().flatten();
        parts.filter_map(|part| part["text"].as_str())
    };
    let mut hits: Vec<Hit> = Vec::new();
    for hit in texts().flat_map(|t| t.split("\n\n---\n\n")).filter_map(hit) {
        if hits.len() < RESULTS && !hits.iter().any(|h| same(&h.source.url, &hit.source.url)) {
            hits.push(hit);
        }
    }
    if hits.is_empty() && !texts().any(|t| t.starts_with("No search results")) {
        return Err("it gave nothing that is a result".into());
    }
    Ok(hits)
}

/// A result of the service: a line for each of its fields, then its text.
fn hit(block: &str) -> Option<Hit> {
    // A note of the service may stand before the first.
    let at = if block.starts_with("Title: ") {
        0
    } else {
        block.find("\nTitle: ")? + 1
    };
    let (fields, text) = block[at..]
        .split_once("\nHighlights:")
        .unwrap_or((&block[at..], ""));
    let field = |name: &str| fields.lines().find_map(|l| l.strip_prefix(name));
    let day = field("Published: ").and_then(|d| d.get(..10));
    let day = day.filter(|d| d.bytes().all(|b| b.is_ascii_digit() || b == b'-'));
    Some(Hit {
        source: Source::new(field("Title: ")?, field("URL: ")?.trim())?,
        day: day.unwrap_or_default().to_owned(),
        text: line(text, TEXT),
    })
}

/// The results as the model reads them.
pub fn told(hits: &[Hit]) -> String {
    if hits.is_empty() {
        return "Nothing was found.".into();
    }
    let lines: Vec<String> = (hits.iter().enumerate())
        .map(|(i, hit)| {
            let Source { title, url } = &hit.source;
            let day = match hit.day.as_str() {
                "" => String::new(),
                day => format!(" ({day})"),
            };
            format!("{}. {title}{day}\n   {url}\n   {}", i + 1, hit.text)
        })
        .collect();
    lines.join("\n")
}

/// The words of a piece of HTML.
fn plain(html: &str) -> String {
    let mut words = String::with_capacity(html.len());
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            c if !tag => words.push(c),
            _ => {}
        }
    }
    unescaped(&words)
}

fn unescaped(text: &str) -> String {
    let named = |name: &str| match name {
        "nbsp" => Some(" "),
        "ndash" => Some("–"),
        "mdash" => Some("—"),
        name => quick_xml::escape::resolve_predefined_entity(name),
    };
    // A page that does not write its `&` as it should is read as it is.
    quick_xml::escape::unescape_with(text, named).map_or_else(|_| text.into(), Into::into)
}

/// The title a page gives itself; empty when it gives none.
pub fn title(html: &str) -> String {
    // It stands near the start.
    let head = &html[..html.floor_char_boundary(64 << 10)];
    let lower = head.to_ascii_lowercase();
    let found = lower.find("<title").and_then(|at| {
        let from = at + lower[at..].find('>')? + 1;
        let to = from + lower[from..].find("</title")?;
        Some(plain(&head[from..to]))
    });
    found.unwrap_or_default()
}

/// What a turn and its sub-agents got from the web.
#[derive(Default)]
pub struct Seen {
    /// What its searches found.
    found: Vec<Source>,
    /// What it opened, and what its provider cites, in that order.
    used: Vec<Source>,
}

impl Seen {
    pub fn found(&mut self, hits: &[Hit]) {
        self.found.extend(hits.iter().map(|h| h.source.clone()));
    }

    /// The reply rests on this page.
    pub fn used(&mut self, source: Source) {
        if !redact_tool_secrets(&source.url).1.is_empty() {
            return;
        }
        match self.used.iter_mut().find(|u| same(&u.url, &source.url)) {
            Some(had) if had.title.is_empty() => had.title = source.title,
            Some(_) => {}
            None => self.used.push(source),
        }
    }

    /// A page was opened in the browser: a source when a search had found it, else it may be any
    /// page the bot works in.
    pub fn browsed(&mut self, url: &str) {
        if let Some(source) = self.found.iter().find(|f| same(&f.url, url)).cloned() {
            self.used(source);
        }
    }

    /// The sources of `reply`: the pages used, and what was found and `reply` names.
    pub fn sources(mut self, reply: &str) -> Vec<Source> {
        for source in std::mem::take(&mut self.found) {
            let used = self.used.iter().any(|u| same(&u.url, &source.url));
            if used || names(reply, &source.url) {
                self.used(source);
            }
        }
        self.used.truncate(sources::MAX);
        self.used
    }
}

/// An address without what does not change the page.
fn page(url: &str) -> &str {
    let url = url.split('#').next().unwrap_or(url);
    url.strip_suffix('/').unwrap_or(url)
}

fn same(a: &str, b: &str) -> bool {
    page(a) == page(b)
}

/// Whether `reply` has the address `url`, and not only a longer one that starts with it.
fn names(reply: &str, url: &str) -> bool {
    let url = page(url);
    reply.match_indices(url).any(|(at, _)| {
        let rest = &reply[at + url.len()..];
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        let mut next = rest.chars();
        match next.next() {
            Some('.' | ',' | ':' | ';' | '!' | '?' | '\'' | ')' | '*' | '_') => {
                !next.next().is_some_and(char::is_alphanumeric)
            }
            Some(c) => !(c.is_alphanumeric() || "/=&%-~+@$".contains(c)),
            None => true,
        }
    })
}
