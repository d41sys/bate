//! The web search that the engine makes itself, for a model whose provider has none: it reads the
//! search page that answers without a key. And the pages a turn read, which are the sources of its
//! reply. What the page says is data from outside.

use crate::tools::{self, Control};
use proto::safety::redact_tool_secrets;
use proto::sources::{self, Source, host, line};
use serde_json::{Map, Value, json};

/// The name of the tool, and of the one a provider runs itself.
pub const WEB_SEARCH: &str = "web_search";
const PAGE: &str = "https://html.duckduckgo.com/html/";
/// The most of the page that is read.
const PAGE_CAP: usize = 1 << 20;
const MAX_QUERY: usize = 400;
/// The most results, and the most characters of the line of text of each.
const RESULTS: usize = 8;
const TEXT: usize = 300;

const SECRET: &str = "Not searched: the query holds a secret, and a search sends it to others.";
const REFUSED: &str = "The search page refused this search, as it does after many of them or when it takes Bate for a robot: do not try again now, but open a page whose address you know, or say that you could not search.";
const UNREACHABLE: &str = "The search page did not answer: open a page whose address you know, or say that you could not search.";
const UNREADABLE: &str = "The search page answered with something that is no list of results: open a page whose address you know, or say that you could not search.";

pub fn definition() -> Value {
    json!({"type": "function", "function": {"name": WEB_SEARCH,
        "description": "Search the web. Gives a few results: the title, the address and a line of text of each. Open the ones you need before you rely on them, and give in your answer the addresses it rests on. The query goes to a search page outside: put nothing private in it.",
        "parameters": {"type": "object", "properties": {
            "query": {"type": "string", "description": "What to look for, in a few words"}},
            "required": ["query"]}}})
}

pub struct Hit {
    source: Source,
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
    let page = std::env::var("BATE_WEB_SEARCH_URL").unwrap_or_else(|_| PAGE.into());
    let url = format!("{page}?q={}", encoded(&query));
    let got = tools::get(&url, PAGE_CAP, control).map_err(|e| {
        if control.aborted() {
            return e;
        }
        eprintln!("the search page was not read: {e}");
        UNREACHABLE.into()
    })?;
    let html = String::from_utf8_lossy(&got.body);
    // It answers a robot with 202 and a puzzle.
    if got.status != 200 || html.contains("anomaly-modal") {
        return Err(REFUSED.into());
    }
    let hits = results(&html);
    if hits.is_empty() && !html.contains("no-result") {
        return Err(UNREADABLE.into());
    }
    Ok(hits)
}

/// The results as the model reads them.
pub fn told(hits: &[Hit]) -> String {
    if hits.is_empty() {
        return "Nothing was found.".into();
    }
    let lines: Vec<String> = (hits.iter().enumerate())
        .map(|(i, hit)| {
            let Source { title, url } = &hit.source;
            format!("{}. {title}\n   {url}\n   {}", i + 1, hit.text)
        })
        .collect();
    lines.join("\n")
}

/// The results of a search page, without its advertisements.
fn results(html: &str) -> Vec<Hit> {
    let links: Vec<Link> = links(html).collect();
    let mut hits: Vec<Hit> = Vec::new();
    for (i, link) in links.iter().enumerate() {
        if !link.is("result__a") {
            continue;
        }
        let Some(source) =
            target(link.href()).and_then(|url| Source::new(&plain(link.inner), &url))
        else {
            continue;
        };
        if hits.iter().any(|h| same(&h.source.url, &source.url)) {
            continue;
        }
        let text = (links[i + 1..].iter())
            .take_while(|l| !l.is("result__a"))
            .find(|l| l.is("result__snippet"))
            .map_or(String::new(), |l| line(&plain(l.inner), TEXT));
        hits.push(Hit { source, text });
        if hits.len() == RESULTS {
            break;
        }
    }
    hits
}

/// The address a result leads to: the page's links go through an address of its own (`uddg`).
/// None for an advertisement.
fn target(href: String) -> Option<String> {
    let url = match href.split_once("uddg=") {
        Some((_, rest)) => decoded(rest.split('&').next().unwrap_or("")),
        None => href,
    };
    (!url.contains("duckduckgo.com/y.js")).then_some(url)
}

/// An `<a …>…</a>` of a page.
struct Link<'a> {
    tag: &'a str,
    inner: &'a str,
}

fn links(html: &str) -> impl Iterator<Item = Link<'_>> {
    html.split("<a ").skip(1).filter_map(|rest| {
        let (tag, rest) = rest.split_once('>')?;
        let (inner, _) = rest.split_once("</a>")?;
        Some(Link { tag, inner })
    })
}

impl Link<'_> {
    fn attribute(&self, name: &str) -> &str {
        let found = self.tag.split_once(name);
        let value = found.and_then(|(_, rest)| rest.strip_prefix("=\""));
        value.and_then(|v| v.split('"').next()).unwrap_or("")
    }

    fn is(&self, class: &str) -> bool {
        self.attribute("class")
            .split_whitespace()
            .any(|c| c == class)
    }

    fn href(&self) -> String {
        unescaped(self.attribute("href"))
    }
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

/// `text` as the value of a field in an address.
fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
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
        let searched = host(&source.url).is_some_and(|h| h.ends_with("duckduckgo.com"));
        if searched || !redact_tool_secrets(&source.url).1.is_empty() {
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
