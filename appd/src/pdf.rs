//! A chat on paper: lays the parts of its Markdown export (`markdown`) out on pages and gives the
//! bytes of a PDF.
//!
//! Core Text draws the words into a PDF context, so they stay words, in the fonts of this Mac.
//! Nothing here opens a file or an address: a picture is its words, and a link is only written
//! into the page. What is drawn is bounded by [`MAX_TEXT`] and [`MAX_PAGES`], which is what Bate
//! itself reads of a PDF.

use crate::markdown::{self, Block, Kind, Look, Part, Side, Span};
use objc2_core_foundation::{
    CFAttributedString, CFDictionary, CFLocale, CFMutableAttributedString, CFMutableData, CFNumber,
    CFRange, CFRetained, CFString, CFType, CFURL, CGPoint, CGRect, CGSize, kCFLocaleCountryCode,
};
use objc2_core_graphics::{
    CGAffineTransformIdentity, CGColor, CGContext, CGDataConsumer, CGPDFContextBeginPage,
    CGPDFContextClose, CGPDFContextCreate, CGPDFContextEndPage, CGPDFContextSetURLForRect,
    kCGPDFContextCreator, kCGPDFContextTitle,
};
use objc2_core_text::{
    CTFont, CTLine, CTTypesetter, kCTFontAttributeName, kCTForegroundColorAttributeName,
    kCTUnderlineStyleAttributeName,
};
use std::collections::HashMap;
use std::ptr;

/// The most text that is drawn: what Bate reads of one document.
const MAX_TEXT: usize = 4 << 20;
/// The most pages: as many as Bate reads.
const MAX_PAGES: usize = 5_000;
/// Words are laid out in pieces of this many characters at most. In a longer run of right-to-left
/// letters (12,000; 10,000 still went well) Core Text loses their order and how they join.
const PIECE: usize = 4_000;

const SIDE: f64 = 56.0;
const TOP: f64 = 56.0;
const FOOT: f64 = 64.0;
/// How far a list or a quote stands in.
const STEP: f64 = 18.0;
const GAP: f64 = 8.0;

const TEXT: Type = Type::new(10.5, 15.0);
const SMALL: Type = Type::new(9.0, 13.0);
const CODE: Type = Type::new(9.0, 13.0);
const CELL: Type = Type::new(9.5, 14.0);
/// The air round code and in a table's cell.
const PAD: f64 = 8.0;
const CELL_PAD: f64 = 5.0;
/// A table with less room than this for a column is written row by row.
const MIN_COLUMN: f64 = 40.0;

type Rgb = (f64, f64, f64);
const INK: Rgb = (0.11, 0.11, 0.12);
const QUIET: Rgb = (0.40, 0.40, 0.43);
const LINK: Rgb = (0.02, 0.33, 0.72);
const LINE: Rgb = (0.82, 0.82, 0.84);
const FILL: Rgb = (0.955, 0.955, 0.965);

/// The size of words and the height of their line, in points.
#[derive(Clone, Copy)]
struct Type {
    size: f64,
    line: f64,
}

impl Type {
    const fn new(size: f64, line: f64) -> Type {
        Type { size, line }
    }
}

type Quote = (usize, usize);

/// Words that are ready to be broken into lines.
struct Words {
    setter: CFRetained<CTTypesetter>,
    /// In UTF-16 units, as every place in it.
    len: isize,
    links: Vec<(isize, isize, String)>,
    struck: Vec<(isize, isize)>,
}

struct Line {
    line: CFRetained<CTLine>,
    width: f64,
    links: Vec<(isize, isize, String)>,
    struck: Vec<(isize, isize)>,
}

struct Paper {
    to: CFRetained<CGContext>,
    width: f64,
    height: f64,
    title: String,
    page: usize,
    /// How far down the page is used.
    y: f64,
    /// The quotes' bars on this page: which, where, from and to.
    bars: Vec<(Quote, f64, f64, f64)>,
    /// The quotes that what is drawn now stands in, and where their bars are.
    within: Vec<(Quote, f64)>,
    /// How many messages were drawn: the quotes of each are numbered from one.
    said: usize,
    fonts: HashMap<(u64, Look), CFRetained<CTFont>>,
    full: bool,
}

/// Draws `export`, the Markdown of a chat, saved on `date`. Words are `clean`ed of secrets as they
/// are read.
pub fn of_chat(
    export: &str,
    date: &str,
    clean: &dyn Fn(&str) -> String,
) -> Result<Vec<u8>, String> {
    let too_long = || "the conversation is too long for a PDF: save it as Markdown".to_owned();
    if export.len() > MAX_TEXT {
        return Err(too_long());
    }
    objc2::rc::autoreleasepool(|_| {
        let parts = markdown::parts(export, clean);
        let title = parts.iter().find_map(|part| match part {
            Part::Title(title) => Some(title.clone()),
            _ => None,
        });
        let data = CFMutableData::new(None, 0).ok_or("no memory")?;
        let mut paper = Paper::new(&data, title.unwrap_or_default())?;
        paper.begin();
        let mut quiet = false;
        for part in &parts {
            match part {
                Part::Title(title) => {
                    paper.plain(title, Type::new(22.0, 28.0), INK, true);
                    paper.y += 2.0;
                    paper.plain(&format!("Saved on {date}"), SMALL, QUIET, false);
                }
                Part::Who(who) => {
                    quiet = who == "Thinking";
                    paper.who(who);
                }
                Part::Note(words) => {
                    paper.gap(GAP);
                    paper.words(words, SMALL, QUIET, 0.0);
                }
                Part::Said(blocks) => paper.blocks(blocks, if quiet { QUIET } else { INK }),
            }
            if paper.full {
                break;
            }
        }
        paper.end();
        CGPDFContextClose(Some(&paper.to));
        if paper.full {
            return Err(too_long());
        }
        Ok(data.to_vec())
    })
}

/// Whether paper here is Letter; elsewhere it is A4.
fn letter() -> bool {
    const LETTER: [&str; 14] = [
        "US", "CA", "MX", "BZ", "CL", "CO", "CR", "GT", "NI", "PA", "PH", "PR", "SV", "VE",
    ];
    // SAFETY: a constant of Core Foundation.
    let key = unsafe { kCFLocaleCountryCode };
    CFLocale::current()
        .and_then(|here| here.value(key))
        .and_then(|country| country.downcast::<CFString>().ok())
        .is_some_and(|country| LETTER.contains(&country.to_string().as_str()))
}

/// The words in pieces of at most [`PIECE`] characters, cut at a space where there is one.
fn pieces(spans: &[Span]) -> Vec<Vec<Span>> {
    let mut out = vec![Vec::new()];
    let mut used = 0;
    for span in spans {
        let mut rest = span.text.as_str();
        while !rest.is_empty() {
            let end = (rest.char_indices().nth(PIECE - used)).map_or(rest.len(), |(at, _)| at);
            let cut = if end == rest.len() {
                end
            } else {
                rest[..end].rfind(' ').map_or(end, |at| at + 1)
            };
            let (now, later) = rest.split_at(cut);
            out.last_mut().expect("never empty").push(Span {
                text: now.to_owned(),
                ..span.clone()
            });
            used += now.chars().count();
            rest = later;
            if !rest.is_empty() || used >= PIECE {
                out.push(Vec::new());
                used = 0;
            }
        }
    }
    if out.len() > 1 && out.last().is_some_and(Vec::is_empty) {
        out.pop();
    }
    out
}

fn heading(level: usize) -> Type {
    match level {
        1 => Type::new(16.0, 21.0),
        2 => Type::new(13.5, 18.0),
        3 => Type::new(12.0, 16.0),
        _ => TEXT,
    }
}

fn plain(text: &str) -> Vec<Span> {
    vec![Span {
        text: text.to_owned(),
        ..Span::default()
    }]
}

fn range(from: isize, to: isize) -> CFRange {
    CFRange {
        location: from,
        length: to - from,
    }
}

impl Words {
    /// Broken into lines of `width`; at any letter with `anywhere`, else between words.
    fn lines(&self, width: f64, anywhere: bool) -> Vec<Line> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < self.len {
            // SAFETY: `at` is within the string of the setter.
            let fits = unsafe {
                if anywhere {
                    self.setter.suggest_cluster_break(at, width)
                } else {
                    self.setter.suggest_line_break(at, width)
                }
            };
            let end = (at + fits.max(1)).min(self.len);
            out.push(self.line(at, end));
            at = end;
        }
        out
    }

    fn line(&self, from: isize, to: isize) -> Line {
        // SAFETY: the range is within the string of the setter.
        let line = unsafe { self.setter.line(range(from, to)) };
        // SAFETY: the three measures may be null.
        let width = unsafe {
            line.typographic_bounds(ptr::null_mut(), ptr::null_mut(), ptr::null_mut())
                - line.trailing_whitespace_width()
        };
        let here = |a: isize, b: isize| (a.max(from), b.min(to));
        Line {
            line,
            width,
            links: (self.links.iter())
                .map(|(a, b, url)| (here(*a, *b), url))
                .filter(|((a, b), _)| a < b)
                .map(|((a, b), url)| (a, b, url.clone()))
                .collect(),
            struck: (self.struck.iter())
                .map(|&(a, b)| here(a, b))
                .filter(|(a, b)| a < b)
                .collect(),
        }
    }
}

impl Paper {
    fn new(data: &CFMutableData, title: String) -> Result<Paper, String> {
        let (width, height) = if letter() {
            (612.0, 792.0)
        } else {
            (595.0, 842.0)
        };
        let page = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, height));
        let consumer = CGDataConsumer::with_cf_data(Some(data)).ok_or("no memory")?;
        // SAFETY: constants of Core Graphics.
        let keys = unsafe { [kCGPDFContextTitle, kCGPDFContextCreator] };
        let (name, creator) = (
            CFString::from_str(&title),
            CFString::from_static_str("Bate"),
        );
        let about = CFDictionary::<CFString, CFString>::from_slices(&keys, &[&name, &creator]);
        // SAFETY: `page` lives through the call; the keys and values are strings, as both keys ask.
        let to = unsafe { CGPDFContextCreate(Some(&consumer), &page, Some(about.as_opaque())) };
        Ok(Paper {
            to: to.ok_or("macOS could not make a PDF")?,
            width,
            height,
            title,
            page: 0,
            y: TOP,
            bars: Vec::new(),
            within: Vec::new(),
            said: 0,
            fonts: HashMap::new(),
            full: false,
        })
    }

    // ---- Pages ----

    fn begin(&mut self) {
        self.page += 1;
        self.full |= self.page > MAX_PAGES;
        self.y = TOP;
        self.bars_to_here();
        // SAFETY: a page needs no dictionary of its own; the matrix is a constant.
        unsafe {
            CGPDFContextBeginPage(Some(&self.to), None);
            CGContext::set_text_matrix(Some(&self.to), CGAffineTransformIdentity);
        }
    }

    fn end(&mut self) {
        self.bars_to_here();
        for (_, x, top, bottom) in std::mem::take(&mut self.bars) {
            self.fill(x, top, 2.0, bottom - top, LINE);
        }
        let (title, top) = (plain(&self.title), self.height - 40.0);
        let number = self.set(&plain(&format!("Page {}", self.page)), SMALL, QUIET);
        let number = number.line(0, number.len);
        let end = self.width - SIDE;
        let name = self.set(&pieces(&title)[0], SMALL, QUIET);
        let room = end - SIDE - number.width - 24.0;
        if let Some(line) = name.lines(room, true).first() {
            self.draw(line, SIDE, top, SMALL);
        }
        self.draw(&number, end - number.width, top, SMALL);
        CGPDFContextEndPage(Some(&self.to));
    }

    /// The bars of the quotes that are open go as far as the page is used; they go on over the
    /// air between two blocks of one quote.
    fn bars_to_here(&mut self) {
        for &(quote, x) in &self.within {
            match self.bars.iter_mut().rev().take(16).find(|b| b.0 == quote) {
                Some(bar) => bar.3 = self.y,
                None => self.bars.push((quote, x, self.y, self.y)),
            }
        }
    }

    fn turn(&mut self) {
        self.end();
        self.begin();
    }

    fn bottom(&self) -> f64 {
        self.height - FOOT
    }

    /// Goes on to the next page when `height` does not fit here.
    fn room(&mut self, height: f64) {
        if self.y + height > self.bottom() && self.y > TOP {
            self.turn();
        }
    }

    /// Air before what comes next; none at the top of a page.
    fn gap(&mut self, height: f64) {
        if self.y > TOP {
            self.y += height;
        }
    }

    // ---- Words ----

    fn font(&mut self, size: f64, look: Look) -> CFRetained<CTFont> {
        // Code is drawn a little smaller, as its letters are wide.
        let size = if look.code && size > CODE.size {
            size * 0.92
        } else {
            size
        };
        let look = Look {
            strike: false,
            ..look
        };
        (self.fonts.entry((size.to_bits(), look)))
            .or_insert_with(|| {
                let name = match (look.code, look.bold, look.italic) {
                    (true, false, false) => "Menlo-Regular",
                    (true, true, false) => "Menlo-Bold",
                    (true, false, true) => "Menlo-Italic",
                    (true, true, true) => "Menlo-BoldItalic",
                    (false, false, false) => "HelveticaNeue",
                    (false, true, false) => "HelveticaNeue-Bold",
                    (false, false, true) => "HelveticaNeue-Italic",
                    (false, true, true) => "HelveticaNeue-BoldItalic",
                };
                // SAFETY: the matrix may be null.
                unsafe { CTFont::with_name(&CFString::from_static_str(name), size, ptr::null()) }
            })
            .clone()
    }

    fn set(&mut self, spans: &[Span], of: Type, ink: Rgb) -> Words {
        let text: String = spans.iter().map(|s| s.text.as_str()).collect();
        let string = CFMutableAttributedString::new(None, 0).expect("memory");
        // SAFETY: an empty range at the start of an empty string.
        unsafe {
            CFMutableAttributedString::replace_string(
                Some(&string),
                range(0, 0),
                Some(&CFString::from_str(&text)),
            );
        }
        let (mut links, mut struck) = (Vec::new(), Vec::new());
        let mut at = 0;
        for span in spans {
            let end = at + span.text.encode_utf16().count() as isize;
            let font = self.font(of.size, span.look);
            let (r, g, b) = if span.link.is_some() { LINK } else { ink };
            let color = CGColor::new_srgb(r, g, b, 1.0);
            let set = |name: &CFString, value: &CFType| {
                // SAFETY: the range is within the string, and each value is of the type that its
                // name asks for: a font, a colour, a number.
                unsafe {
                    CFMutableAttributedString::set_attribute(
                        Some(&string),
                        range(at, end),
                        Some(name),
                        Some(value),
                    );
                }
            };
            // SAFETY: constants of Core Text.
            let (of_font, of_color, of_line) = unsafe {
                (
                    kCTFontAttributeName,
                    kCTForegroundColorAttributeName,
                    kCTUnderlineStyleAttributeName,
                )
            };
            set(of_font, &font);
            set(of_color, &color);
            if let Some(url) = &span.link {
                set(of_line, &CFNumber::new_i32(1));
                links.push((at, end, url.clone()));
            }
            if span.look.strike {
                struck.push((at, end));
            }
            at = end;
        }
        let string: &CFAttributedString = &string;
        Words {
            // SAFETY: the attributes are of the types Core Text asks for, as set above.
            setter: unsafe { CTTypesetter::with_attributed_string(string) },
            len: at,
            links,
            struck,
        }
    }

    /// Draws `line` in the height of one line of `of` that starts at `top`.
    fn draw(&self, line: &Line, x: f64, top: f64, of: Type) {
        let base = self.height - top - (of.line * 0.5 + of.size * 0.35);
        CGContext::set_text_position(Some(&self.to), x, base);
        // SAFETY: the context is a page that has begun.
        unsafe { line.line.draw(&self.to) };
        let place = |at: isize| {
            // SAFETY: the second offset may be null.
            x + unsafe { line.line.offset_for_string_index(at, ptr::null_mut()) }
        };
        for (from, to, url) in &line.links {
            let (a, b) = (place(*from), place(*to));
            let bytes = url.as_bytes();
            // SAFETY: the bytes are ASCII and live through the call; the last is the encoding
            // ASCII.
            let url = unsafe {
                CFURL::with_bytes(None, bytes.as_ptr(), bytes.len() as isize, 0x0600, None)
            };
            if let Some(url) = url {
                let (x, y) = (a.min(b), self.height - top - of.line);
                let area = CGRect::new(CGPoint::new(x, y), CGSize::new((b - a).abs(), of.line));
                CGPDFContextSetURLForRect(Some(&self.to), &url, area);
            }
        }
        for &(from, to) in &line.struck {
            let (a, b) = (place(from), place(to));
            let middle = self.height - base - of.size * 0.26;
            self.fill(a.min(b), middle, (b - a).abs(), 0.7, INK);
        }
    }

    fn fill(&self, x: f64, top: f64, width: f64, height: f64, (r, g, b): Rgb) {
        let at = CGPoint::new(x, self.height - top - height);
        CGContext::set_rgb_fill_color(Some(&self.to), r, g, b, 1.0);
        CGContext::fill_rect(Some(&self.to), CGRect::new(at, CGSize::new(width, height)));
    }

    fn plain(&mut self, text: &str, of: Type, ink: Rgb, bold: bool) {
        let mut words = plain(text);
        words[0].look.bold = bold;
        self.words(&words, of, ink, 0.0);
    }

    /// A paragraph, `indent` in from the side. Its first two lines are on one page.
    fn words(&mut self, spans: &[Span], of: Type, ink: Rgb, indent: f64) {
        let width = self.width - 2.0 * SIDE - indent;
        for piece in pieces(spans) {
            if self.full {
                return;
            }
            let lines = self.set(&piece, of, ink).lines(width, false);
            self.room(of.line * lines.len().min(2) as f64);
            for line in &lines {
                self.room(of.line);
                if self.full {
                    return;
                }
                self.draw(line, SIDE + indent, self.y, of);
                self.y += of.line;
            }
        }
    }

    fn who(&mut self, who: &str) {
        if who == "You" {
            self.gap(20.0);
            // With the name and the first two lines under it.
            self.room(14.0 + 3.0 * TEXT.line);
            self.fill(SIDE, self.y, self.width - 2.0 * SIDE, 0.5, LINE);
            self.y += 12.0;
        } else {
            self.gap(14.0);
            self.room(3.0 * TEXT.line);
        }
        self.plain(who, TEXT, if who == "Thinking" { QUIET } else { INK }, true);
        self.y += 2.0;
    }

    // ---- Blocks ----

    fn blocks(&mut self, blocks: &[Block], ink: Rgb) {
        self.said += 1;
        let mut before: Option<&Block> = None;
        for (at, block) in blocks.iter().enumerate() {
            if self.full {
                return;
            }
            if let Some(before) = before {
                let items = block.marker.is_some() && before.depth > 0;
                self.gap(match block.kind {
                    Kind::Heading(..) => 14.0,
                    _ if items => 3.0,
                    _ => GAP,
                });
            }
            let start = self.start(block, blocks.get(at + 1));
            self.block(block, start, ink);
            before = Some(block);
        }
    }

    /// How much of `block` has to be on one page with its start: two lines, and with a heading
    /// those of what comes after it.
    fn start(&mut self, block: &Block, next: Option<&Block>) -> f64 {
        match &block.kind {
            Kind::Heading(level, _) => {
                let next = next.filter(|b| !matches!(b.kind, Kind::Heading(..)));
                let next = next.map_or(2.0 * TEXT.line, |next| self.start(next, None));
                heading(*level).line + GAP + next
            }
            Kind::Code(code) => {
                let width = self.width - 2.0 * SIDE - STEP * block.depth as f64;
                let rows: usize = (code.split('\n').take(2))
                    .map(|line| self.rows_of_code(line, width, INK).len())
                    .sum();
                let height = rows as f64 * CODE.line + 2.0 * PAD;
                // What no page holds starts where it stands.
                if height > (self.bottom() - TOP) / 2.0 {
                    2.0 * (CODE.line + PAD)
                } else {
                    height
                }
            }
            Kind::Rule => GAP,
            _ => 2.0 * TEXT.line,
        }
    }

    fn block(&mut self, block: &Block, start: f64, ink: Rgb) {
        let indent = STEP * block.depth as f64;
        self.within = (block.quotes.iter())
            .map(|&(id, depth)| ((self.said, id), SIDE + STEP * depth as f64 + 4.0))
            .collect();
        self.bars_to_here();
        if block.marker.is_some() || matches!(block.kind, Kind::Heading(..) | Kind::Code(_)) {
            self.room(start);
        }
        if self.full {
            return;
        }
        if let Some(marker) = &block.marker {
            let marker = self.set(&plain(marker), TEXT, ink);
            let marker = marker.line(0, marker.len);
            let x = SIDE + indent - 6.0 - marker.width;
            self.draw(&marker, x, self.y, TEXT);
        }
        match &block.kind {
            Kind::Heading(level, words) => {
                let mut words = words.clone();
                words.iter_mut().for_each(|s| s.look.bold = true);
                self.words(&words, heading(*level), ink, indent);
            }
            Kind::Text(words) if words.is_empty() => self.y += TEXT.line,
            Kind::Text(words) => self.words(words, TEXT, ink, indent),
            Kind::Code(code) => self.code(code, ink, indent),
            Kind::Table(sides, rows) => self.table(sides, rows, ink, indent),
            Kind::Rule => {
                self.room(GAP);
                self.fill(
                    SIDE + indent,
                    self.y + 3.0,
                    self.width - 2.0 * SIDE - indent,
                    0.5,
                    LINE,
                );
                self.y += 6.0;
            }
        }
        self.bars_to_here();
        self.within.clear();
    }

    /// Code on a fill: a line of it that is too long goes on under itself, and stays together.
    fn code(&mut self, code: &str, ink: Rgb, indent: f64) {
        let (x, width) = (SIDE + indent, self.width - 2.0 * SIDE - indent);
        let mut chunk: Vec<Option<Line>> = Vec::new();
        let whole = ((self.bottom() - TOP - 2.0 * PAD) / CODE.line) as usize;
        for line in code.split('\n') {
            if self.full {
                return;
            }
            let lines = self.rows_of_code(line, width, ink);
            let left = ((self.bottom() - self.y - 2.0 * PAD) / CODE.line) as usize;
            if chunk.len() + lines.len() > left && lines.len() <= whole {
                self.lines_of_code(&mut chunk, x, width);
                if self.y > TOP {
                    self.turn();
                }
            }
            for line in lines {
                let left = ((self.bottom() - self.y - 2.0 * PAD) / CODE.line) as usize;
                if chunk.len() >= left {
                    self.lines_of_code(&mut chunk, x, width);
                    if self.y > TOP {
                        self.turn();
                    }
                    if self.full {
                        return;
                    }
                }
                chunk.push(line);
            }
        }
        self.lines_of_code(&mut chunk, x, width);
    }

    /// A line of code, broken to fit `width`; `None`: an empty row.
    fn rows_of_code(&mut self, line: &str, width: f64, ink: Rgb) -> Vec<Option<Line>> {
        let mut words = plain(line);
        words[0].look.code = true;
        let mut rows = Vec::new();
        for piece in pieces(&words) {
            let set = self.set(&piece, CODE, ink);
            rows.extend(set.lines(width - 2.0 * PAD, true).into_iter().map(Some));
        }
        if rows.is_empty() {
            rows.push(None);
        }
        rows
    }

    fn lines_of_code(&mut self, lines: &mut Vec<Option<Line>>, x: f64, width: f64) {
        if lines.is_empty() {
            return;
        }
        let height = CODE.line * lines.len() as f64 + 2.0 * PAD;
        self.fill(x, self.y, width, height, FILL);
        for (at, line) in lines.drain(..).enumerate() {
            if let Some(line) = line {
                let top = self.y + PAD + CODE.line * at as f64;
                self.draw(&line, x + PAD, top, CODE);
            }
        }
        self.y += height;
    }

    fn table(&mut self, sides: &[Side], rows: &[Vec<Vec<Span>>], ink: Rgb, indent: f64) {
        let room = self.width - 2.0 * SIDE - indent;
        if sides.len() as f64 * MIN_COLUMN > room {
            return self.row_by_row(rows, ink, indent);
        }
        let bold = |cell: &[Span]| -> Vec<Span> {
            let mut cell = cell.to_vec();
            cell.iter_mut().for_each(|s| s.look.bold = true);
            cell
        };
        // As wide as its words, or a fair share of what the narrower ones leave.
        let mut wants = vec![0.0f64; sides.len()];
        for (at, row) in rows.iter().enumerate() {
            for (cell, want) in row.iter().zip(&mut wants) {
                let cell = if at == 0 { bold(cell) } else { cell.clone() };
                for piece in pieces(&cell) {
                    for line in self.set(&piece, CELL, ink).lines(f64::from(1 << 20), false) {
                        *want = want.max(line.width.ceil() + 2.0 * PAD + 1.0);
                    }
                }
            }
        }
        let mut order: Vec<usize> = (0..wants.len()).collect();
        order.sort_by(|&a, &b| wants[a].total_cmp(&wants[b]));
        let (mut left, mut widths) = (room, wants);
        for (n, &at) in order.iter().enumerate() {
            let share = left / (order.len() - n) as f64;
            widths[at] = widths[at].clamp(2.0 * PAD + 8.0, share);
            left -= widths[at];
        }
        let head: Vec<_> = rows[0].iter().map(|cell| bold(cell)).collect();
        self.row(&head, None, sides, &widths, ink, indent);
        for row in &rows[1..] {
            if self.full {
                return;
            }
            self.row(row, Some(&head), sides, &widths, ink, indent);
        }
    }

    /// One row, on one page when a page holds it; `head` is written again where a page starts.
    fn row(
        &mut self,
        cells: &[Vec<Span>],
        head: Option<&[Vec<Span>]>,
        sides: &[Side],
        widths: &[f64],
        ink: Rgb,
        indent: f64,
    ) {
        let cells: Vec<Vec<Line>> = (cells.iter().zip(widths))
            .map(|(cell, width)| {
                (pieces(cell).iter())
                    .flat_map(|p| self.set(p, CELL, ink).lines(width - 2.0 * PAD, false))
                    .collect()
            })
            .collect();
        let all = cells.iter().map(Vec::len).max().unwrap_or(0).max(1);
        let fits = |from: f64, paper: &Paper| {
            ((paper.bottom() - from - 2.0 * CELL_PAD) / CELL.line).max(0.0) as usize
        };
        let mut done = 0;
        while done < all && !self.full {
            let left = all - done;
            let mut now = fits(self.y, self).min(left);
            // A head is not the last on its page.
            let wants = if head.is_none() { left + 2 } else { left };
            if self.y > TOP && fits(self.y, self) < wants && (now == 0 || wants <= fits(TOP, self))
            {
                self.turn();
                if self.full {
                    return;
                }
                // A head that takes much of a page is not written again.
                if let Some(head) = head
                    && self.head_is_low(head, widths, ink)
                {
                    self.row(head, None, sides, widths, ink, indent);
                }
                now = fits(self.y, self).min(left);
            }
            let now = now.max(1);
            let height = CELL.line * now as f64 + 2.0 * CELL_PAD;
            let wide: f64 = widths.iter().sum();
            if head.is_none() {
                self.fill(SIDE + indent, self.y, wide, height, FILL);
            }
            let mut x = SIDE + indent;
            for ((lines, width), side) in cells.iter().zip(widths).zip(sides) {
                for (at, line) in lines.iter().skip(done).take(now).enumerate() {
                    let free = width - 2.0 * PAD - line.width;
                    let shift = match side {
                        Side::Start => 0.0,
                        Side::Middle => free / 2.0,
                        Side::End => free,
                    };
                    let top = self.y + CELL_PAD + CELL.line * at as f64;
                    self.draw(line, x + PAD + shift.max(0.0), top, CELL);
                }
                x += width;
            }
            self.y += height;
            done += now;
            self.fill(SIDE + indent, self.y - 0.5, wide, 0.5, LINE);
        }
    }

    fn head_is_low(&mut self, head: &[Vec<Span>], widths: &[f64], ink: Rgb) -> bool {
        (head.iter().zip(widths)).all(|(cell, width)| {
            let chars: usize = cell.iter().map(|s| s.text.chars().count()).sum();
            chars < 1000
                && self
                    .set(cell, CELL, ink)
                    .lines(width - 2.0 * PAD, false)
                    .len()
                    <= 6
        })
    }

    /// A table with more columns than the page has room for: each cell after its column's name.
    fn row_by_row(&mut self, rows: &[Vec<Vec<Span>>], ink: Rgb, indent: f64) {
        // With only its head, the names are all there is.
        let none = [vec![Vec::new(); rows[0].len()]];
        let rows_of_it = if rows.len() > 1 { &rows[1..] } else { &none };
        for (at, row) in rows_of_it.iter().enumerate() {
            if at > 0 {
                self.gap(GAP);
            }
            for (name, cell) in rows[0].iter().zip(row) {
                if self.full {
                    return;
                }
                let mut words = name.clone();
                words.extend(plain(": "));
                words.iter_mut().for_each(|s| s.look.bold = true);
                words.extend(cell.iter().cloned());
                self.words(&words, CELL, ink, indent);
            }
        }
    }
}
