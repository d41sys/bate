//! What a chat's Markdown export holds, as blocks and words to lay out on paper (`pdf`).
//!
//! The export's own lines are told apart here; what was said is quoted in it, and
//! `pulldown-cmark` reads that. The text is from anyone, so nesting is bounded and nothing here
//! recurses on it.
//!
//! Taking the marks away can put together what they kept apart (`ab\_cd`), so words are `clean`ed
//! of secrets again as they will be read.

use pulldown_cmark::{Alignment, Event, Options, Parser, Tag, TagEnd};
use std::mem::take;

/// How deep lists and quotes stand in each other; deeper ones stand no further in.
const MAX_DEPTH: usize = 8;
const MAX_LINK: usize = 2048;
/// How much of an address is printed after the words of a link; its host always is.
const PRINTED_LINK: usize = 80;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub look: Look,
    /// An address of the web or of mail, as a PDF takes it.
    pub link: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Start,
    Middle,
    End,
}

#[derive(Debug)]
pub enum Kind {
    Heading(usize, Vec<Span>),
    Text(Vec<Span>),
    Code(String),
    /// The first row is the head.
    Table(Vec<Side>, Vec<Vec<Vec<Span>>>),
    Rule,
}

#[derive(Debug)]
pub struct Block {
    /// How many lists and quotes it stands in.
    pub depth: usize,
    /// The quotes among them: which one, and at what depth.
    pub quotes: Vec<(usize, usize)>,
    /// The bullet or number before it.
    pub marker: Option<String>,
    pub kind: Kind,
}

/// A part of the export, in its order.
pub enum Part {
    /// The name at the top.
    Title(String),
    /// Who or what the next words are of.
    Who(String),
    /// A line of the export's own: a tool that was used, a reply that was stopped.
    Note(Vec<Span>),
    Said(Vec<Block>),
}

type Clean<'a> = &'a dyn Fn(&str) -> String;

/// Takes the export apart. What was said is quoted in it, line by line, so nothing in there is
/// taken for a part.
pub fn parts(export: &str, clean: Clean) -> Vec<Part> {
    let plain: String = export.replace('\t', "    ").chars().filter(shown).collect();
    let plain = clean(&plain);
    let said = |line: &str| {
        let rest = line.strip_prefix('>')?;
        Some(format!("{}\n", rest.strip_prefix(' ').unwrap_or(rest)))
    };
    let mut out = Vec::new();
    let mut lines = plain.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(mut quoted) = said(line) {
            while let Some(more) = lines.peek().and_then(|l| said(l)) {
                quoted.push_str(&more);
                lines.next();
            }
            out.push(Part::Said(blocks(&quoted, clean)));
        } else if let Some(title) = line.strip_prefix("# ") {
            out.push(Part::Title(title.to_owned()));
        } else if line.starts_with('#') {
            out.push(Part::Who(line.trim_start_matches('#').trim().to_owned()));
        } else {
            out.extend(
                blocks(line, clean)
                    .into_iter()
                    .filter_map(|b| match b.kind {
                        Kind::Text(words) => Some(Part::Note(words)),
                        _ => None,
                    }),
            );
        }
    }
    out
}

/// Not a control character, nor one that turns the direction of the text after it, which could
/// make words or an address read as others.
fn shown(c: &char) -> bool {
    *c == '\n'
        || !(c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
}

fn blocks(text: &str, clean: Clean) -> Vec<Block> {
    let mut reader = Reader {
        clean,
        out: Vec::new(),
        depth: 0,
        quotes: Vec::new(),
        quoted: 0,
        lists: Vec::new(),
        marker: None,
        now: Vec::new(),
        look: Look::default(),
        looks: Vec::new(),
        link: None,
        link_words: String::new(),
        sides: Vec::new(),
        rows: Vec::new(),
    };
    let known = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(text, known) {
        match event {
            Event::Start(tag) => reader.start(tag),
            Event::End(tag) => reader.end(tag),
            Event::InlineHtml(tag) if matches!(&*tag, "<br>" | "<br/>" | "<br />") => {
                reader.say("\n");
            }
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => reader.say(&text),
            Event::Code(text) => {
                reader.look.code = true;
                reader.say(&text);
                reader.look.code = false;
            }
            // A chat's line ends where its writer ended it, as the window shows it.
            Event::SoftBreak | Event::HardBreak => reader.say("\n"),
            Event::Rule => {
                reader.flush();
                reader.push(Kind::Rule);
            }
            Event::TaskListMarker(done) => {
                reader.marker = Some(if done { "☑" } else { "☐" }.to_owned());
            }
            // Formulas and footnotes are not asked for.
            _ => {}
        }
    }
    reader.flush();
    reader.out
}

struct Reader<'c> {
    clean: Clean<'c>,
    out: Vec<Block>,
    depth: usize,
    /// As in `Block`.
    quotes: Vec<(usize, usize)>,
    /// How many quotes there were.
    quoted: usize,
    /// The next number of each open list; `None`: it has bullets.
    lists: Vec<Option<u64>>,
    /// The mark of an item that has no block yet.
    marker: Option<String>,
    /// The words of the block that is read now.
    now: Vec<Span>,
    look: Look,
    /// The looks that `look` goes back to.
    looks: Vec<Look>,
    link: Option<String>,
    link_words: String,
    sides: Vec<Side>,
    rows: Vec<Vec<Vec<Span>>>,
}

impl Reader<'_> {
    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Emphasis | Tag::Strong | Tag::Strikethrough => {
                self.looks.push(self.look);
                self.look.italic |= tag == Tag::Emphasis;
                self.look.bold |= tag == Tag::Strong;
                self.look.strike |= tag == Tag::Strikethrough;
            }
            Tag::Link { dest_url, .. } => self.link = address(&dest_url, self.clean),
            // A picture is never fetched: its words stand for it.
            Tag::Image { .. } => self.say("[Picture: "),
            Tag::List(first) => {
                self.flush();
                self.lists.push(first);
            }
            Tag::Item => {
                self.item_is_whole();
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}.", *n - 1)
                    }
                    _ => "•".to_owned(),
                });
                self.depth += 1;
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quoted += 1;
                if self.depth < MAX_DEPTH {
                    self.quotes.push((self.quoted, self.depth));
                }
                self.depth += 1;
            }
            Tag::Table(sides) => {
                self.flush();
                let side = |side: Alignment| match side {
                    Alignment::None | Alignment::Left => Side::Start,
                    Alignment::Center => Side::Middle,
                    Alignment::Right => Side::End,
                };
                self.sides = sides.into_iter().map(side).collect();
            }
            Tag::TableHead | Tag::TableRow => self.rows.push(Vec::new()),
            _ => self.flush(),
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.look = self.looks.pop().unwrap_or_default();
            }
            TagEnd::Link => self.end_link(),
            TagEnd::Image => {
                if let Some(last) = self.now.last_mut()
                    && last.text.ends_with("[Picture: ")
                {
                    last.text.truncate(last.text.len() - 2);
                }
                self.say("]");
            }
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::Item => {
                self.item_is_whole();
                self.depth -= 1;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.depth -= 1;
                if self.depth < MAX_DEPTH {
                    self.quotes.pop();
                }
            }
            TagEnd::Heading(level) => {
                let words = self.words();
                self.push(Kind::Heading(level as usize, words));
            }
            TagEnd::CodeBlock => {
                let code: String = self.now.drain(..).map(|span| span.text).collect();
                let code = (self.clean)(code.strip_suffix('\n').unwrap_or(&code));
                self.push(Kind::Code(code));
            }
            TagEnd::TableCell => {
                let words = self.words();
                self.rows
                    .last_mut()
                    .expect("a cell is in a row")
                    .push(words);
            }
            TagEnd::Table => {
                let table = Kind::Table(take(&mut self.sides), take(&mut self.rows));
                self.push(table);
            }
            _ => self.flush(),
        }
    }

    fn push(&mut self, kind: Kind) {
        self.out.push(Block {
            depth: self.depth.min(MAX_DEPTH),
            quotes: self.quotes.clone(),
            marker: self.marker.take(),
            kind,
        });
    }

    /// The words so far are a paragraph.
    fn flush(&mut self) {
        let words = self.words();
        if !words.is_empty() {
            self.push(Kind::Text(words));
        }
    }

    /// An item with nothing in it still shows its mark.
    fn item_is_whole(&mut self) {
        self.flush();
        if self.marker.is_some() {
            self.push(Kind::Text(Vec::new()));
        }
    }

    fn say(&mut self, text: &str) {
        if self.link.is_some() {
            self.link_words.push_str(text);
        }
        // `&#27;` is a control character only now.
        let text = text.chars().filter(shown);
        match self.now.last_mut() {
            Some(last) if last.look == self.look && last.link == self.link => {
                last.text.extend(text);
            }
            _ => self.now.push(Span {
                text: text.collect(),
                look: self.look,
                link: self.link.clone(),
            }),
        }
    }

    /// On paper nobody sees where a link goes, and its words may say another place.
    fn end_link(&mut self) {
        let words = take(&mut self.link_words);
        let Some(link) = self.link.take() else {
            return;
        };
        // Where the host starts, or whom a `mailto:` is for.
        let mut from = link.find(':').map_or(0, |at| at + 1);
        if link[from..].starts_with("//") {
            from += 2;
        }
        let bare = |s: &str| s.strip_suffix('/').unwrap_or(s).to_owned();
        let said = bare(&encoded(words.trim()));
        if said == bare(&link) || said == bare(&link[from..]) {
            return;
        }
        let end = link[from..]
            .find(['/', '?', '#'])
            .map_or(link.len(), |at| from + at);
        let cut = end.max(PRINTED_LINK);
        self.say(" (");
        self.link = Some(link.clone());
        match link.get(..cut) {
            Some(start) if cut < link.len() => self.say(&format!("{start}…")),
            _ => self.say(&link),
        }
        self.link = None;
        self.link_words.clear();
        self.say(")");
    }

    fn words(&mut self) -> Vec<Span> {
        let mut out = Vec::new();
        for span in take(&mut self.now) {
            if span.link.is_some() || span.look.code {
                out.push(span);
            } else {
                linked(span, self.clean, &mut out);
            }
        }
        if let Some(last) = out.last_mut() {
            last.text.truncate(last.text.trim_end().len());
        }
        out.retain(|span| !span.text.is_empty());
        let whole: String = out.iter().map(|s| s.text.as_str()).collect();
        let cleaned = (self.clean)(&whole);
        if cleaned != whole {
            return vec![Span {
                text: cleaned,
                ..Span::default()
            }];
        }
        out
    }
}

/// `span` in pieces, so that each address written out in it is a link.
fn linked(mut span: Span, clean: Clean, out: &mut Vec<Span>) {
    let text = take(&mut span.text);
    let (mut done, mut before) = (0, ' ');
    for (at, c) in text.char_indices() {
        let starts = at >= done && !before.is_alphanumeric() && is_web(&text[at..]);
        before = c;
        if !starts {
            continue;
        }
        let rest = &text[at..];
        // No further than an address may be long, so that many in a row stay cheap.
        let ends =
            |&(i, c): &(usize, char)| i > MAX_LINK || c.is_whitespace() || "<>\"`|".contains(c);
        let end = rest.char_indices().find(ends).map_or(rest.len(), |e| e.0);
        let mut to = &rest[..end];
        if to.len() > MAX_LINK {
            continue;
        }
        // What ends the sentence is not of the address, nor is a bracket that opened before it.
        let mut over = to
            .matches(')')
            .count()
            .saturating_sub(to.matches('(').count());
        while let Some(c) = to.chars().next_back() {
            if c == ')' && over > 0 {
                over -= 1;
            } else if !".,;:!?*_~'’”]".contains(c) {
                break;
            }
            to = &to[..to.len() - c.len_utf8()];
        }
        let piece = |text: &str, link| Span {
            text: text.to_owned(),
            look: span.look,
            link,
        };
        out.push(piece(&text[done..at], None));
        out.push(piece(to, address(to, clean)));
        done = at + to.len();
    }
    span.text = text[done..].to_owned();
    out.push(span);
}

fn is_web(address: &str) -> bool {
    ["http://", "https://", "mailto:"].iter().any(|scheme| {
        (address.as_bytes().get(..scheme.len()))
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme.as_bytes()))
    })
}

/// `address` as it may stand in the PDF: of the web or of mail only.
fn address(address: &str, clean: Clean) -> Option<String> {
    if !is_web(address) || address.len() > MAX_LINK {
        return None;
    }
    let out = encoded(address);
    (clean(address) == address && clean(&out) == out).then_some(out)
}

fn encoded(address: &str) -> String {
    let address: String = address.chars().filter(shown).collect();
    let mut out = String::with_capacity(address.len());
    for b in address.bytes() {
        if b.is_ascii_graphic() && !b"\"<>\\^`{|}".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
