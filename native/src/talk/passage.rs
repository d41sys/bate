//! **Comment** on a passage of a reply: an item in the menu of the text selected in it. The
//! passage goes into the message box as a quote, after what is typed there, with the caret on the
//! line below it. Nothing is sent.
//!
//! weft hands the selection over as the Markdown it is from: a piece inside one paragraph, one item
//! or one block of code exactly, and, when it goes over several, the whole lines it touches. What
//! goes into the box is the words of that as the reply shows them.

use crate::app::{App, COMPOSER};
use crate::chat::{Item, Shown};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;
use weft::Act;

/// How many characters of a passage go into the box, as Quick Ask takes of a selected text.
const MAX_PASSAGE: usize = 10_000;

const BLANK: &str = "\n\n";
const LINE: &str = "\n";
const CELL: &str = " | ";

/// The person chose Comment on `picked`, a piece of the Markdown of the reply `id`.
pub fn comment(app: &mut App, act: &mut Act, id: i64, picked: &str) {
    let quote = app.shown.iter().find_map(|shown| match shown {
        Shown::Item(Item::Reply { id: of, text }) if *of == id => Some(quoted(&read(text, picked))),
        _ => None,
    });
    let Some(quote) = quote.filter(|q| !q.is_empty()) else {
        return;
    };
    let text = below(&app.text, &quote);
    app.type_composer(&text);
    crate::slash::changed(app);
    act.focus(COMPOSER);
    act.set_caret(COMPOSER, text.len());
}

/// `quote` in a paragraph of its own after what is `typed`, and the line for the comment.
fn below(typed: &str, quote: &str) -> String {
    let gap = match typed.len() - typed.trim_end_matches('\n').len() {
        _ if typed.is_empty() => "",
        0 => BLANK,
        1 => LINE,
        _ => "",
    };
    format!("{typed}{gap}{quote}\n")
}

/// Every line of `words` as a line of a quote, so that none of them reads as the person's own; a
/// passage that is too long ends in a mark.
fn quoted(words: &str) -> String {
    let words = words.trim_start_matches('\n').trim_end();
    let (words, cut) = match words.char_indices().nth(MAX_PASSAGE) {
        Some((at, _)) => (words[..at].trim_end(), "…"),
        None => (words, ""),
    };
    let lines: Vec<String> = words
        .lines()
        .map(|line| format!("> {line}").trim_end().to_owned())
        .collect();
    lines.join(LINE) + cut
}

/// What the piece `picked` of the Markdown `source` says on the screen. Only the whole source tells
/// whether the piece is code or words, so it is looked for there.
fn read(source: &str, picked: &str) -> String {
    source
        .match_indices(picked)
        .map(|(at, _)| at..at + picked.len())
        .chain(by_lines(source, picked))
        // The same letters may be in an address first, which is not shown.
        .map(|at| shown(source, at))
        .find(|words| !words.trim().is_empty())
        .unwrap_or_else(|| picked.to_owned())
}

/// Where the lines of `picked` are in `source`, when what has no words of its own (a rule, a
/// picture) was left out between them: the shortest place that has them all in order.
fn by_lines(source: &str, picked: &str) -> Option<Range<usize>> {
    let mut at = 0;
    let mut have: Vec<(usize, &str)> = Vec::new();
    for line in source.split_inclusive('\n') {
        if !line.trim().is_empty() {
            have.push((at, line.trim_end()));
        }
        at += line.len();
    }
    let mut want = picked.lines().map(str::trim_end).filter(|l| !l.is_empty());
    let first = want.next()?;
    let starts = have.iter().enumerate().filter(|(_, (_, l))| *l == first);
    starts
        .filter_map(|(n, (from, line))| {
            let mut to = from + line.len();
            let mut rest = have[n + 1..].iter();
            for wanted in want.clone() {
                let (at, line) = rest.find(|(_, l)| *l == wanted)?;
                to = at + line.len();
            }
            Some(*from..to)
        })
        .min_by_key(|at| at.len())
}

/// The words of `source` that come from `at`, in lines as a copy of them has: a mark before an
/// item, a blank line between paragraphs.
fn shown(source: &str, at: Range<usize>) -> String {
    // What the reply is drawn with (weft-md).
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM
        | Options::ENABLE_FOOTNOTES;
    let mut words = Words {
        source,
        at,
        out: String::new(),
        gap: None,
        marks: String::new(),
    };
    // The next number of each list around, None for one with dots, and how far in an item is.
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut depth = 0;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        let between = if lists.is_empty() { BLANK } else { LINE };
        match event {
            Event::Start(Tag::List(first)) => {
                words.begin(between);
                lists.push(first);
            }
            Event::Start(Tag::Item) => {
                let mark = match lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}{}. ", "  ".repeat(depth), *n - 1)
                    }
                    _ => format!("{}- ", "  ".repeat(depth)),
                };
                words.mark(range.start, &mark);
                depth += 1;
            }
            Event::TaskListMarker(done) => {
                words.mark(range.start, if done { "[x] " } else { "[ ] " });
            }
            Event::Start(Tag::BlockQuote(_)) => {
                words.begin(between);
                depth += 1;
            }
            Event::Start(
                Tag::Paragraph
                | Tag::Heading { .. }
                | Tag::CodeBlock(_)
                | Tag::HtmlBlock
                | Tag::Table(_),
            ) => words.begin(between),
            Event::End(TagEnd::Item) => {
                depth -= 1;
                words.marks.clear();
                words.gap = Some(LINE);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                words.gap = Some(if lists.is_empty() { BLANK } else { LINE });
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                depth -= 1;
                words.gap = Some(between);
            }
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::CodeBlock
                | TagEnd::HtmlBlock
                | TagEnd::Table,
            )
            | Event::Rule => words.gap = Some(between),
            Event::End(TagEnd::TableCell) => words.gap = Some(CELL),
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => words.gap = Some(LINE),
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => words.add(range, &t),
            Event::Code(t) => {
                // Its marks are not shown, so a cut is one of the words between them.
                let inner = source[range.clone()].find(&*t).map(|n| range.start + n);
                words.add(inner.map_or(range, |from| from..from + t.len()), &t);
            }
            // A formula is drawn: what it is written as says which one.
            Event::InlineMath(_) | Event::DisplayMath(_) | Event::FootnoteReference(_) => {
                words.add(range.clone(), &source[range]);
            }
            Event::SoftBreak => words.add(range, " "),
            Event::HardBreak => words.add(range, LINE),
            Event::Start(_) | Event::End(_) => {}
        }
    }
    words.out
}

struct Words<'a> {
    source: &'a str,
    /// The part of the source that is read.
    at: Range<usize>,
    out: String,
    /// What goes before the next words, once there are some.
    gap: Option<&'static str>,
    /// The marks of the items around that have no words yet.
    marks: String,
}

impl Words<'_> {
    /// A block begins: in an item it may follow words that no block held.
    fn begin(&mut self, between: &'static str) {
        self.gap.get_or_insert(between);
    }

    fn mark(&mut self, from: usize, mark: &str) {
        if self.at.contains(&from) {
            self.marks.push_str(mark);
        }
    }

    /// Adds `text`, which `range` of the source says, as far as that is read.
    fn add(&mut self, range: Range<usize>, text: &str) {
        let (from, to) = (range.start.max(self.at.start), range.end.min(self.at.end));
        if from >= to {
            return;
        }
        // Words that are not written as they are shown (`&amp;`) have no place to be cut at.
        let text = if self.source[range.clone()] == *text {
            &self.source[from..to]
        } else {
            text
        };
        if let Some(gap) = self.gap.take()
            && !self.out.is_empty()
        {
            self.out.truncate(self.out.trim_end_matches('\n').len());
            self.out.push_str(gap);
        }
        self.out.push_str(&self.marks);
        self.marks.clear();
        self.out.push_str(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = "See [the list](https://a.example/crates) &amp; **three *kinds***.\n\n---\n\n\
        - Moved **pears**\n  1. one\n  2. `two`\n- Left\n\nNow crates:\n\n\
        ```rust\n# a * b * c\n    __init__(\"x\")\n```\n\n| A | B |\n| - | - |\n| 1 | **2** |\n\nEnd.";

    #[test]
    fn a_passage_is_the_words_on_the_screen_and_code_is_as_it_is_written() {
        let all = "See the list & three kinds.\n\n- Moved pears\n  1. one\n  2. two\n- Left\n\n\
            Now crates:\n\n# a * b * c\n    __init__(\"x\")\n\nA | B\n1 | 2\n\nEnd.";
        assert_eq!(read(REPLY, REPLY), all);
        // The rule has no words, so what weft gives has it not.
        let over = "See [the list](https://a.example/crates) &amp; **three *kinds***.\n\n- Moved **pears**";
        assert_eq!(
            read(REPLY, over),
            "See the list & three kinds.\n\n- Moved pears"
        );
        assert_eq!(read(REPLY, "ears**\n  1. on"), "ears\n  1. on");
        assert_eq!(
            read(REPLY, " * b * c\n    __init__"),
            " * b * c\n    __init__"
        );
        assert_eq!(
            read(REPLY, "```rust\n# a * b * c\n    __init__(\"x\")\n```"),
            "# a * b * c\n    __init__(\"x\")\n"
        );
        // First in an address, which is not shown.
        assert_eq!(read(REPLY, "crates"), "crates");
        assert_eq!(read(REPLY, "example/crates"), "example/crates");
    }

    #[test]
    fn every_line_is_quoted_and_what_was_typed_stays() {
        let quote = quoted("\n    one\n\ntwo\n");
        assert_eq!(quote, ">     one\n>\n> two");
        assert_eq!(below("", &quote), format!("{quote}\n"));
        assert_eq!(below("Typed", "> q"), "Typed\n\n> q\n");
        assert_eq!(below("> p\n", "> q"), "> p\n\n> q\n");
        assert_eq!(below("> p\nYes\n\n", "> q"), "> p\nYes\n\n> q\n");
        let long = quoted(&"é\n".repeat(MAX_PASSAGE));
        assert!(long.ends_with("> é…") && long.chars().count() < 3 * MAX_PASSAGE);
    }
}
