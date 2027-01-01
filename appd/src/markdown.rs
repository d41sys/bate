//! What a chat's Markdown export holds, as blocks and words to lay out on paper (`pdf`).
//!
//! It reads the Markdown that people and models write: headings, lists, quotes, code, tables,
//! rules, emphasis and links. What it does not know stays as the words it is. The text is from
//! anyone, so nesting is bounded and every pass is linear in its length.
//!
//! Taking the marks away can put together what they kept apart (`ab\_cd`), so words are `clean`ed
//! of secrets again as they will be read.

use std::collections::HashMap;
use std::ops::AddAssign;

/// How deep lists and quotes stand in each other; deeper ones are words.
const MAX_DEPTH: usize = 8;
const MAX_LINK: usize = 2048;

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
    /// The first row is the head; every row has a cell for each side.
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
    let plain: String = export
        .replace('\t', "    ")
        .chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .collect();
    let plain = clean(&plain);
    let mut out = Vec::new();
    let mut lines = plain.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(first) = said(line) {
            let mut quoted = vec![first];
            while let Some(more) = lines.peek().and_then(|l| said(l)) {
                quoted.push(more);
                lines.next();
            }
            let mut reader = Reader {
                out: Vec::new(),
                quotes: 0,
                clean,
            };
            reader.blocks(&quoted, 0, &[], &mut None);
            out.push(Part::Said(reader.out));
        } else if let Some(title) = line.strip_prefix("# ") {
            out.push(Part::Title(title.to_owned()));
        } else if line.starts_with('#') {
            out.push(Part::Who(line.trim_start_matches('#').trim().to_owned()));
        } else if !line.trim().is_empty() {
            out.push(Part::Note(spans(line, clean)));
        }
    }
    out
}

fn said(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The mark and the length of the fence that `line` opens.
fn fence(line: &str) -> Option<(u8, usize)> {
    let line = line.trim_start();
    let mark = *line.as_bytes().first()?;
    let long = line.bytes().take_while(|&b| b == mark).count();
    let opens = long >= 3 && (mark == b'~' || mark == b'`' && !line[long..].contains('`'));
    opens.then_some((mark, long))
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let line = line.trim();
    let level = line.bytes().take_while(|&b| b == b'#').count();
    let rest = &line[level..];
    if !(1..=6).contains(&level) || !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    let rest = rest.trim();
    let bare = rest.trim_end_matches('#');
    let rest = if bare.is_empty() || bare.ends_with(' ') {
        bare.trim_end()
    } else {
        rest
    };
    Some((level, rest))
}

fn rule(line: &str) -> bool {
    let mut marks = line.bytes().filter(|&b| b != b' ');
    let Some(first) = marks.next().filter(|b| b"-*_".contains(b)) else {
        return false;
    };
    let mut more = 0;
    marks.all(|b| {
        more += 1;
        b == first
    }) && more >= 2
}

/// The bullet or number that `line` starts with, and where its words start.
fn item(line: &str) -> Option<(String, usize)> {
    let at = indent(line);
    let rest = &line[at..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (marker, long) = match rest.as_bytes().get(digits)? {
        b'-' | b'*' | b'+' if digits == 0 => ("•".to_owned(), 1),
        b'.' | b')' if (1..=9).contains(&digits) => (rest[..=digits].to_owned(), digits + 1),
        _ => return None,
    };
    let after = &rest[long..];
    let air = indent(after);
    if !after.is_empty() && air == 0 {
        return None;
    }
    // Five spaces and more are code in the item, one space after its mark.
    Some((
        marker,
        at + long + if (1..=4).contains(&air) { air } else { 1 },
    ))
}

/// Whether `line` ends the paragraph before it.
fn starts(line: &str) -> bool {
    if indent(line) >= 4 {
        return false;
    }
    let bare = line.trim_start();
    bare.starts_with('>')
        || fence(bare).is_some()
        || heading(bare).is_some()
        || rule(bare)
        || item(bare).is_some_and(|(marker, at)| {
            bare.len() > at && (marker == "•" || matches!(&*marker, "1." | "1)"))
        })
}

/// The cells of a table's row.
fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let mut out = vec![String::new()];
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let cell = out.last_mut().expect("never empty");
        match c {
            '\\' if chars.peek() == Some(&'|') => cell.extend(chars.next()),
            '|' if chars.peek().is_none() => break,
            '|' => out.push(String::new()),
            c => cell.push(c),
        }
    }
    out
}

/// The line under a table's head.
fn sides(line: &str) -> Option<Vec<Side>> {
    if !line.contains('-') || !line.contains(['|', ':']) {
        return None;
    }
    cells(line)
        .iter()
        .map(|cell| {
            let cell = cell.trim();
            let bare = cell.strip_prefix(':').unwrap_or(cell);
            let dashes = bare.strip_suffix(':').unwrap_or(bare);
            if dashes.is_empty() || dashes.bytes().any(|b| b != b'-') {
                return None;
            }
            Some(match (cell.starts_with(':'), bare.ends_with(':')) {
                (true, true) => Side::Middle,
                (false, true) => Side::End,
                _ => Side::Start,
            })
        })
        .collect()
}

struct Reader<'c> {
    out: Vec<Block>,
    quotes: usize,
    clean: Clean<'c>,
}

impl Reader<'_> {
    fn push(
        &mut self,
        depth: usize,
        quotes: &[(usize, usize)],
        marker: &mut Option<String>,
        kind: Kind,
    ) {
        self.out.push(Block {
            depth,
            quotes: quotes.to_vec(),
            marker: marker.take(),
            kind,
        });
    }

    fn blocks(
        &mut self,
        lines: &[&str],
        depth: usize,
        quotes: &[(usize, usize)],
        marker: &mut Option<String>,
    ) {
        let mut at = 0;
        while at < lines.len() {
            let line = lines[at];
            let (bare, air) = (line.trim(), indent(line));
            at += 1;
            if bare.is_empty() {
                continue;
            }
            if air >= 4 {
                let from = at - 1;
                while at < lines.len() && (indent(lines[at]) >= 4 || lines[at].trim().is_empty()) {
                    at += 1;
                }
                let code: Vec<&str> = (lines[from..at].iter())
                    .map(|l| l.get(4..).unwrap_or(""))
                    .collect();
                let code = code.join("\n").trim_end().to_owned();
                self.push(depth, quotes, marker, Kind::Code(code));
            } else if let Some((mark, long)) = fence(line) {
                let from = at;
                let closes = |l: &str| {
                    let l = l.trim();
                    l.len() >= long && l.bytes().all(|b| b == mark)
                };
                while at < lines.len() && !closes(lines[at]) {
                    at += 1;
                }
                let code: Vec<&str> = (lines[from..at].iter())
                    .map(|l| &l[indent(l).min(air)..])
                    .collect();
                at += 1;
                self.push(depth, quotes, marker, Kind::Code(code.join("\n")));
            } else if let Some((level, words)) = heading(line) {
                let words = spans(words, self.clean);
                self.push(depth, quotes, marker, Kind::Heading(level, words));
            } else if rule(bare) {
                self.push(depth, quotes, marker, Kind::Rule);
            } else if bare.starts_with('>') && depth < MAX_DEPTH {
                let mut inner = vec![said(bare).unwrap_or("")];
                while at < lines.len() {
                    let next = lines[at].trim_start();
                    match said(next) {
                        Some(rest) => inner.push(rest),
                        // A line of the same paragraph may leave its mark out.
                        None if !next.is_empty()
                            && !starts(next)
                            && inner.last().is_some_and(|l| !l.trim().is_empty()) =>
                        {
                            inner.push(next);
                        }
                        None => break,
                    }
                    at += 1;
                }
                self.quotes += 1;
                let mut within = quotes.to_vec();
                within.push((self.quotes, depth));
                self.blocks(&inner, depth + 1, &within, marker);
            } else if let Some((mark, words)) = item(line).filter(|_| depth < MAX_DEPTH) {
                let mut inner = vec![line.get(words..).unwrap_or("")];
                while at < lines.len() {
                    let next = lines[at];
                    if next.trim().is_empty() {
                        inner.push("");
                    } else if indent(next) >= words {
                        inner.push(&next[words..]);
                    } else if inner.last().is_some_and(|l| !l.is_empty())
                        && !starts(next)
                        && item(next).is_none()
                    {
                        inner.push(next.trim_start());
                    } else {
                        break;
                    }
                    at += 1;
                }
                let mut mark = mark;
                for (task, sign) in [("[ ] ", "☐"), ("[x] ", "☑"), ("[X] ", "☑")] {
                    if let Some(rest) = inner[0].strip_prefix(task) {
                        (inner[0], mark) = (rest, sign.to_owned());
                    }
                }
                let mut mark = Some(mark);
                self.blocks(&inner, depth + 1, quotes, &mut mark);
                if mark.is_some() {
                    self.push(depth + 1, quotes, &mut mark, Kind::Text(Vec::new()));
                }
            } else if let Some(sides) = (lines.get(at))
                .filter(|_| bare.contains('|'))
                .and_then(|next| sides(next))
                .filter(|sides| sides.len() == cells(bare).len())
            {
                let mut rows = vec![self.row(bare, sides.len())];
                at += 1;
                while at < lines.len() && !lines[at].trim().is_empty() && !starts(lines[at]) {
                    rows.push(self.row(lines[at], sides.len()));
                    at += 1;
                }
                self.push(depth, quotes, marker, Kind::Table(sides, rows));
            } else {
                let mut words = line.trim_start().to_owned();
                let mut level = None;
                while at < lines.len() && !lines[at].trim().is_empty() {
                    let next = lines[at].trim();
                    if next.bytes().all(|b| b == b'=') || next.bytes().all(|b| b == b'-') {
                        level = Some(if next.starts_with('=') { 1 } else { 2 });
                        at += 1;
                        break;
                    }
                    if starts(lines[at]) {
                        break;
                    }
                    // A chat's line ends where its writer ended it, as the window shows it.
                    words.truncate(words.trim_end().len());
                    if words.ends_with('\\') {
                        words.pop();
                    }
                    words.push('\n');
                    words.push_str(next);
                    at += 1;
                }
                let words = spans(words.trim_end(), self.clean);
                let kind = match level {
                    Some(level) => Kind::Heading(level, words),
                    None => Kind::Text(words),
                };
                self.push(depth, quotes, marker, kind);
            }
        }
    }

    fn row(&self, line: &str, columns: usize) -> Vec<Vec<Span>> {
        let mut row: Vec<_> = (cells(line).iter())
            .take(columns)
            .map(|cell| spans(cell.trim(), self.clean))
            .collect();
        row.resize(columns, Vec::new());
        row
    }
}

// ---- Words ----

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
    let mut out = String::with_capacity(address.len());
    for b in address.bytes() {
        if b.is_ascii_graphic() && !b"\"<>\\^`{|}".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    (clean(address) == address && clean(&out) == out).then_some(out)
}

enum Piece {
    Words(String),
    Code(String),
    /// Marks of emphasis that are left: those without a partner are words.
    Marks(u8, usize),
    /// A link starts here, or ends.
    Link(Option<String>),
}

const BOLD: usize = 0;
const ITALIC: usize = 1;
const STRIKE: usize = 2;

#[derive(Default)]
struct Words {
    pieces: Vec<Piece>,
    now: String,
    /// The pieces of marks that can open, for `*`, `_` and `~`.
    open: [Vec<usize>; 3],
    /// Where emphasis begins (1) and ends (-1): the piece, and which.
    turns: HashMap<(usize, usize), i32>,
}

impl Words {
    fn piece(&mut self, piece: Piece) {
        if !self.now.is_empty() {
            self.pieces
                .push(Piece::Words(std::mem::take(&mut self.now)));
        }
        self.pieces.push(piece);
    }

    fn marks(&mut self, mark: u8, long: usize, opens: bool, closes: bool) {
        self.piece(Piece::Marks(mark, long));
        let at = self.pieces.len() - 1;
        let open = &mut self.open[match mark {
            b'*' => 0,
            b'_' => 1,
            _ => 2,
        }];
        let mut left = long;
        while closes && left > 0 {
            let Some(&from) = open.last() else { break };
            let Piece::Marks(_, have) = &mut self.pieces[from] else {
                break;
            };
            let two = left >= 2 && *have >= 2;
            let (take, what) = match (mark, two) {
                (b'~', true) => (2, STRIKE),
                (b'~', false) => break,
                (_, true) => (2, BOLD),
                (_, false) => (1, ITALIC),
            };
            *have -= take;
            left -= take;
            if *have == 0 {
                open.pop();
            }
            self.turns.entry((from, what)).or_default().add_assign(1);
            self.turns.entry((at, what)).or_default().add_assign(-1);
        }
        if opens && left > 0 {
            open.push(at);
        }
        self.pieces[at] = Piece::Marks(mark, left);
    }
}

/// The words of one paragraph, heading or cell.
pub fn spans(text: &str, clean: Clean) -> Vec<Span> {
    let b = text.as_bytes();
    let mut words = Words::default();
    let brackets = pairs(b);
    let ticks = ticks(b);
    // Where the link that is open ends, and where the text goes on after it.
    let mut link: Option<(usize, usize)> = None;
    let mut at = 0;
    while at < b.len() {
        let run = || b[at..].iter().take_while(|&&c| c == b[at]).count();
        let before = text[..at].chars().next_back();
        match b[at] {
            b'\\' if b.get(at + 1).is_some_and(u8::is_ascii_punctuation) => {
                words.now.push(b[at + 1] as char);
                at += 2;
            }
            b'`' => {
                let long = run();
                let ends = (ticks.get(&long)).and_then(|all| {
                    let next = all.partition_point(|&p| p <= at);
                    all.get(next).copied()
                });
                if let Some(end) = ends {
                    let code = text[at + long..end].replace('\n', " ");
                    let inner = (code.strip_prefix(' '))
                        .and_then(|c| c.strip_suffix(' '))
                        .filter(|c| !c.trim().is_empty());
                    words.piece(Piece::Code(inner.unwrap_or(&code).to_owned()));
                    at = end + long;
                } else {
                    words.now.push_str(&text[at..at + long]);
                    at += long;
                }
            }
            mark @ (b'*' | b'_' | b'~') => {
                let long = run();
                let after = text[at + long..].chars().next();
                let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
                let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
                let sign = |c: Option<char>| !space(c) && !word(c);
                let left = !space(after) && (!sign(after) || space(before) || sign(before));
                let right = !space(before) && (!sign(before) || space(after) || sign(after));
                let (opens, closes) = if mark == b'_' {
                    (left && !word(before), right && !word(after))
                } else {
                    (left, right)
                };
                words.marks(mark, long, opens, closes);
                at += long;
            }
            b'!' if b.get(at + 1) == Some(&b'[') => {
                // A picture is never fetched: its words stand for it.
                if let Some((close, end, _)) = target(text, &brackets, at + 1) {
                    let says = text[at + 2..close].trim();
                    words.now.push_str(&match says {
                        "" => "[Picture]".to_owned(),
                        says => format!("[Picture: {says}]"),
                    });
                    at = end;
                } else {
                    words.now.push('!');
                    at += 1;
                }
            }
            b'[' if link.is_none() => {
                if let Some((close, end, to)) = target(text, &brackets, at) {
                    words.piece(Piece::Link(address(to, clean)));
                    link = Some((close, end));
                } else {
                    words.now.push('[');
                }
                at += 1;
            }
            b']' if link.is_some_and(|(close, _)| close == at) => {
                words.piece(Piece::Link(None));
                at = link.take().expect("checked").1;
            }
            b'<' => {
                let near = &b[at + 1..b.len().min(at + 1 + MAX_LINK)];
                let end = near.iter().position(|&c| matches!(c, b'>' | b' ' | b'\n'));
                let inner = end
                    .filter(|&e| near[e] == b'>')
                    .map(|e| &text[at + 1..at + 1 + e]);
                match inner {
                    Some(to) if link.is_none() && is_web(to) => {
                        words.piece(Piece::Link(address(to, clean)));
                        words.now.push_str(to);
                        words.piece(Piece::Link(None));
                        at += to.len() + 2;
                    }
                    Some(tag) if matches!(tag, "br" | "br/" | "BR") => {
                        words.now.push('\n');
                        at += tag.len() + 2;
                    }
                    _ => {
                        words.now.push('<');
                        at += 1;
                    }
                }
            }
            b'&' => {
                let known = [
                    ("&amp;", '&'),
                    ("&lt;", '<'),
                    ("&gt;", '>'),
                    ("&quot;", '"'),
                    ("&#39;", '\''),
                    ("&nbsp;", '\u{a0}'),
                ];
                let found = known.iter().find(|(name, _)| text[at..].starts_with(name));
                let (long, sign) = found.map_or((1, '&'), |(name, sign)| (name.len(), *sign));
                words.now.push(sign);
                at += long;
            }
            b'h' | b'H' | b'm' | b'M'
                if link.is_none()
                    && !before.is_some_and(char::is_alphanumeric)
                    && is_web(&text[at..]) =>
            {
                let rest = &text[at..];
                let end = rest
                    .find(|c: char| c.is_whitespace() || "<>\"`|".contains(c))
                    .unwrap_or(rest.len());
                let mut to = &rest[..end];
                // What ends the sentence is not of the address.
                while let Some(c) = to.chars().next_back().filter(|&c| {
                    ".,;:!?*_~'’”]".contains(c)
                        || c == ')' && to.matches(')').count() > to.matches('(').count()
                }) {
                    to = &to[..to.len() - c.len_utf8()];
                }
                words.piece(Piece::Link(address(to, clean)));
                words.now.push_str(to);
                words.piece(Piece::Link(None));
                at += to.len();
            }
            _ => {
                let c = text[at..].chars().next().expect("within the text");
                words.now.push(c);
                at += c.len_utf8();
            }
        }
    }
    words.piece(Piece::Words(String::new()));

    let mut out: Vec<Span> = Vec::new();
    let mut deep = [0i32; 3];
    let mut link = None;
    for (at, piece) in words.pieces.into_iter().enumerate() {
        let turn = |what: usize| words.turns.get(&(at, what)).copied().unwrap_or(0);
        let turns = [turn(BOLD), turn(ITALIC), turn(STRIKE)];
        // Marks that are left stand outside of what they close and open.
        for (d, t) in deep.iter_mut().zip(turns) {
            *d += t.min(0);
        }
        let mut look = Look {
            bold: deep[BOLD] > 0,
            italic: deep[ITALIC] > 0,
            strike: deep[STRIKE] > 0,
            code: false,
        };
        let text = match piece {
            Piece::Words(text) => text,
            Piece::Code(text) => {
                look.code = true;
                text
            }
            Piece::Marks(mark, left) => String::from(mark as char).repeat(left),
            Piece::Link(to) => {
                link = to;
                String::new()
            }
        };
        for (d, t) in deep.iter_mut().zip(turns) {
            *d += t.max(0);
        }
        if text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.look == look && last.link == link => last.text.push_str(&text),
            _ => out.push(Span {
                text,
                look,
                link: link.clone(),
            }),
        }
    }
    let whole: String = out.iter().map(|s| s.text.as_str()).collect();
    let cleaned = clean(&whole);
    if cleaned != whole {
        return vec![Span {
            text: cleaned,
            ..Span::default()
        }];
    }
    out
}

/// For each `[` its `]`.
fn pairs(b: &[u8]) -> HashMap<usize, usize> {
    let (mut open, mut pairs) = (Vec::new(), HashMap::new());
    let mut at = 0;
    while at < b.len() {
        match b[at] {
            b'\\' => at += 1,
            b'[' => open.push(at),
            b']' => {
                if let Some(from) = open.pop() {
                    pairs.insert(from, at);
                }
            }
            _ => {}
        }
        at += 1;
    }
    pairs
}

/// Where the runs of backticks start, by their length.
fn ticks(b: &[u8]) -> HashMap<usize, Vec<usize>> {
    let mut runs: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut at = 0;
    while at < b.len() {
        let long = b[at..].iter().take_while(|&&c| c == b'`').count();
        if long > 0 {
            runs.entry(long).or_default().push(at);
        }
        at += long.max(1);
    }
    runs
}

/// The link whose words open at `at`: where they close, where it ends, and its address.
fn target<'t>(
    text: &'t str,
    brackets: &HashMap<usize, usize>,
    at: usize,
) -> Option<(usize, usize, &'t str)> {
    let b = text.as_bytes();
    let close = *brackets.get(&at)?;
    if b.get(close + 1) != Some(&b'(') {
        return None;
    }
    let from = close + 2;
    let most = b.len().min(from + 2 * MAX_LINK);
    let (mut deep, mut end, mut quote) = (0, None, None);
    for (i, &c) in b[..most].iter().enumerate().skip(from) {
        match c {
            _ if quote.is_some() => {
                if quote == Some(c) {
                    quote = None;
                }
            }
            b'"' | b'\'' if b[i - 1] == b' ' => quote = Some(c),
            b'(' => deep += 1,
            b')' if deep > 0 => deep -= 1,
            b')' => {
                end = Some(i);
                break;
            }
            _ => {}
        }
    }
    let end = end?;
    let to = text[from..end].trim();
    let to = match to.strip_prefix('<') {
        Some(rest) => rest.split('>').next(),
        None => to.split_whitespace().next(),
    };
    Some((close, end + 1, to.unwrap_or("")))
}
