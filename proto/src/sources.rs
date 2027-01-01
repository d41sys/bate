//! The pages a reply rests on, as the engine gives them at the end of a turn that used the web
//! (`Event::Sources`). Title and address come from outside: they are bounded and hold nothing
//! that cannot be seen.

use serde::{Deserialize, Serialize};

/// The most sources one turn has.
pub const MAX: usize = 20;
/// The most characters of a title.
const MAX_TITLE: usize = 200;
/// The most bytes of an address: a longer one is not a source.
const MAX_URL: usize = 2048;

/// Who searches the web for a bot: in a turn, as the service found when it sent the prompt, or
/// were its switch on (`searcher` of `Bot`). Never two of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Searcher {
    #[default]
    Nobody,
    /// The provider, by its own tool.
    Provider,
    /// Bate, by the engine's tool `web_search`.
    Bate,
}

impl Searcher {
    pub fn is_nobody(&self) -> bool {
        *self == Searcher::Nobody
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// Empty when the page gave none.
    pub title: String,
    pub url: String,
}

impl Source {
    /// `None` when `url` is not an `http` or `https` address that can be shown as it is.
    pub fn new(title: &str, url: &str) -> Option<Source> {
        let hidden = |c: char| c.is_whitespace() || crate::brief::is_unseen(c) || c.is_control();
        let fine = url.len() <= MAX_URL && !url.contains(hidden) && !host(url)?.is_empty();
        fine.then(|| Source {
            title: line(title, MAX_TITLE),
            url: url.to_owned(),
        })
    }

    /// The site's name, as a person says it.
    pub fn site(&self) -> &str {
        let host = host(&self.url).unwrap_or(&self.url);
        host.strip_prefix("www.").unwrap_or(host)
    }
}

/// The host (and port) of an `http` or `https` address; none for another, and for one that
/// carries a name to sign in with.
pub fn host(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    if !["http", "https"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    (!authority.contains('@')).then_some(authority)
}

/// `text` as one line of at most `most` characters, with nothing in it that cannot be seen.
pub fn line(text: &str, most: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()) {
        let mut seen = word
            .chars()
            .filter(|&c| !crate::brief::is_unseen(c))
            .peekable();
        if seen.peek().is_none() {
            continue;
        }
        if count > 0 {
            out.push(' ');
            count += 1;
        }
        for c in seen {
            if count >= most {
                out.push('…');
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}
