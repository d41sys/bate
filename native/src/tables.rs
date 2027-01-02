//! The tables of a reply, taken out of its Markdown: their cells as plain words, in what a
//! spreadsheet reads (CSV, text with tabs, HTML), and in another order. What is done with them in
//! the window is `table_view`'s.
//!
//! A table can come from a page or a file the bot read, so a cell is data: nothing in it may run
//! as a formula in the program it is pasted or opened in ([`harmless`]).

use pulldown_cmark::{Alignment, Event, Options, Parser, Tag, TagEnd};
use std::borrow::Cow;
use std::cmp::Ordering;
use weft::SortOrder;

/// A table as it is written. Every row has as many cells as the head.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    pub head: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// The columns whose cells the Markdown sets at the end.
    pub at_end: Vec<bool>,
}

/// The Markdown as a reply is drawn from it (`parse` in weft-md's `block.rs`), so that what is a
/// table here is one there.
fn parser(markdown: &str) -> Parser<'_> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM
        | Options::ENABLE_FOOTNOTES;
    Parser::new_ext(markdown, options)
}

/// Whether `markdown` has a table. Most text has no `|`, and is not parsed for it.
pub fn any(markdown: &str) -> bool {
    markdown.contains('|')
        && parser(markdown).any(|event| matches!(event, Event::Start(Tag::Table(_))))
}

/// The tables of `markdown`, from its start to its end. Bold, links and code in a cell are their
/// words; a `<br>` is a line break.
pub fn of(markdown: &str) -> Vec<Table> {
    let mut all: Vec<Table> = Vec::new();
    let mut inside = false;
    let (mut row, mut cell) = (Vec::new(), String::new());
    for (event, range) in parser(markdown).into_offset_iter() {
        match event {
            Event::Start(Tag::Table(aligns)) => {
                inside = true;
                all.push(Table {
                    at_end: aligns.iter().map(|a| *a == Alignment::Right).collect(),
                    ..Table::default()
                });
            }
            Event::End(TagEnd::Table) => inside = false,
            _ if !inside => {}
            Event::End(TagEnd::TableCell) => {
                let lines: Vec<&str> = cell.trim().split('\n').map(str::trim).collect();
                row.push(lines.join("\n"));
                cell.clear();
            }
            Event::End(TagEnd::TableHead) => {
                if let Some(table) = all.last_mut() {
                    table.head = std::mem::take(&mut row);
                }
            }
            Event::End(TagEnd::TableRow) => {
                if let Some(table) = all.last_mut() {
                    // The parser adds the cells a row lacks, but only so many in one answer.
                    row.resize(table.head.len(), String::new());
                    table.rows.push(std::mem::take(&mut row));
                }
            }
            Event::Text(words) | Event::Code(words) => cell.push_str(&words),
            Event::InlineHtml(tag) if is_break(&tag) => cell.push('\n'),
            // Any other tag is shown as it is written (`Vec<String>`), and a formula between
            // dollars has no plainer words.
            Event::InlineHtml(tag) => cell.push_str(&tag),
            Event::InlineMath(_) | Event::DisplayMath(_) => cell.push_str(&markdown[range]),
            Event::FootnoteReference(label) => {
                cell.push('[');
                cell.push_str(&label);
                cell.push(']');
            }
            _ => {}
        }
    }
    all
}

fn is_break(tag: &str) -> bool {
    tag.trim_matches(['<', '>', '/', ' '])
        .eq_ignore_ascii_case("br")
}

/// `cell` on one line, with a space where it had a tab or a line break.
pub fn on_one_line(cell: &str) -> Cow<'_, str> {
    let breaks = |c: char| {
        matches!(
            c,
            '\t' | '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        )
    };
    if cell.contains(breaks) {
        cell.replace(breaks, " ").into()
    } else {
        cell.into()
    }
}

/// `cell` so that no spreadsheet runs it: what starts as a formula does gets a `'` in front,
/// unless it is a plain number or a dash for no value. The signs of full width start one in an
/// East Asian Excel.
fn harmless(cell: Cow<'_, str>) -> Cow<'_, str> {
    let starts = cell.starts_with(['=', '+', '-', '@', '\t', '\r', '＝', '＋', '－', '＠']);
    if starts && !is_blank(&cell) && number(&cell, '.').or(number(&cell, ',')).is_none() {
        format!("'{cell}").into()
    } else {
        cell
    }
}

const CURRENCY: [char; 8] = ['$', '€', '£', '¥', '₫', 'đ', '₩', '₹'];

/// The number `words` are, when they are nothing else: `-5`, `1,234.5`, `12%`, `$3`, `1e-5`.
/// `decimal` is the mark before the fraction, `.` or `,`; the other one parts the thousands.
fn number(words: &str, decimal: char) -> Option<f64> {
    fn digits(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
    }
    let thousands = if decimal == '.' { ',' } else { '.' };
    // Whether there is a sign, and it is a minus.
    let sign = |s: &mut &str| {
        let rest = s.strip_prefix(['+', '-', '−'])?;
        let below = !s.starts_with('+');
        *s = rest;
        Some(below)
    };
    let mut rest = words.trim();
    let mut below = sign(&mut rest);
    if let Some(amount) = rest.strip_prefix(CURRENCY) {
        rest = amount.trim_start();
        below = below.or_else(|| sign(&mut rest));
    } else if let Some(amount) = rest.strip_suffix(CURRENCY) {
        rest = amount.trim_end();
    }
    let percent = rest.strip_suffix('%').map(str::trim_end);
    let rest = percent.unwrap_or(rest);
    let (amount, power) = match rest.split_once(['e', 'E']) {
        Some((amount, power)) => {
            digits(power.trim_start_matches(['+', '-'])).then_some(())?;
            (amount, power.parse::<i32>().ok()?)
        }
        None => (rest, 0),
    };
    let (whole, fraction) = match amount.split_once(decimal) {
        Some((whole, fraction)) => (whole, digits(fraction).then_some(fraction)?),
        None => (amount, ""),
    };
    let mut groups = whole.split(thousands);
    let first = groups.next().unwrap_or("");
    let grouped = whole.len() > first.len();
    let fits = if grouped {
        digits(first)
            && first.len() <= 3
            && !first.starts_with('0')
            && groups.all(|g| g.len() == 3 && digits(g))
    } else {
        digits(first) || (first.is_empty() && !fraction.is_empty())
    };
    fits.then_some(())?;
    let plain = format!("{}.{fraction}0e{power}", whole.replace(thousands, ""));
    let value: f64 = plain.parse().ok()?;
    let value = if percent.is_some() {
        value / 100.0
    } else {
        value
    };
    Some(if below == Some(true) { -value } else { value })
}

/// Whether `cell` says nothing: it is empty, or a dash that stands for no value.
fn is_blank(cell: &str) -> bool {
    cell.chars().all(|c| matches!(c, '-' | '–' | '—'))
}

/// `words` as they are put in order: by their letters, whatever their case and their marks (the
/// words themselves part two that are equal so).
fn letters(words: &str) -> String {
    #[cfg(target_os = "macos")]
    let words = objc2_foundation::NSString::from_str(words)
        .decomposedStringWithCanonicalMapping()
        .to_string();
    (words.chars())
        .filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'đ' { 'd' } else { c })
        .collect()
}

/// What is between two cells of a CSV file on this Mac: Excel looks for a `;` where a comma is the
/// mark before a fraction, as in Vietnam, and reads a file with commas there as one column.
pub fn separator() -> char {
    #[cfg(target_os = "macos")]
    if objc2_foundation::NSLocale::currentLocale()
        .decimalSeparator()
        .to_string()
        == ","
    {
        return ';';
    }
    ','
}

impl Table {
    fn cells(&self, column: usize) -> impl Iterator<Item = &str> {
        self.rows.iter().map(move |row| row[column].as_str())
    }

    /// The mark before a fraction in `column`: a comma when a number there can only be read so
    /// (`1.234,5`, `1.234.567`), or when every point there stands before three figures (`900 đ`,
    /// `1.500 đ`).
    fn decimal(&self, column: usize) -> char {
        let (mut thousands, mut fraction) = (false, false);
        for cell in self.cells(column) {
            match (number(cell, '.'), number(cell, ',')) {
                (None, Some(_)) => return ',',
                (Some(_), None) => fraction = true,
                (Some(_), Some(_)) if cell.contains('.') => thousands = true,
                // `1,234`
                (Some(_), Some(_)) if cell.contains(',') => fraction = true,
                _ => {}
            }
        }
        if thousands && !fraction { ',' } else { '.' }
    }

    /// Whether `column` has numbers and nothing else.
    pub fn is_numbers(&self, column: usize) -> bool {
        let decimal = self.decimal(column);
        let mut said = (self.cells(column))
            .filter(|cell| !is_blank(cell))
            .peekable();
        said.peek().is_some() && said.all(|cell| number(cell, decimal).is_some())
    }

    /// The numbers of the rows, sorted by a column or as they are written. Numbers go before words,
    /// and what is empty is last either way; rows that are equal stay as they are written.
    pub fn order(&self, sort: Option<(usize, SortOrder)>) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        let Some((column, way)) = sort else {
            return order;
        };
        enum Value<'a> {
            Number(f64),
            Words(String, &'a str),
        }
        let decimal = self.decimal(column);
        let values: Vec<Option<Value>> = (self.cells(column))
            .map(|cell| {
                (!is_blank(cell)).then(|| match number(cell, decimal) {
                    Some(n) => Value::Number(n),
                    None => Value::Words(letters(cell), cell),
                })
            })
            .collect();
        order.sort_by(|&a, &b| {
            let (a, b) = match (&values[a], &values[b]) {
                (Some(a), Some(b)) => (a, b),
                (a, b) => return a.is_none().cmp(&b.is_none()),
            };
            let up = match (a, b) {
                (Value::Number(a), Value::Number(b)) => a.total_cmp(b),
                (Value::Number(_), Value::Words(..)) => Ordering::Less,
                (Value::Words(..), Value::Number(_)) => Ordering::Greater,
                (Value::Words(a, whole_a), Value::Words(b, whole_b)) => {
                    a.cmp(b).then_with(|| whole_a.cmp(whole_b))
                }
            };
            match way {
                SortOrder::Descending => up.reverse(),
                _ => up,
            }
        });
        order
    }

    /// The table with these rows and columns, in this order.
    pub fn arranged(&self, rows: &[usize], columns: &[usize]) -> Table {
        let line = |cells: &[String]| columns.iter().map(|&c| cells[c].clone()).collect();
        Table {
            head: line(&self.head),
            rows: rows.iter().map(|&r| line(&self.rows[r])).collect(),
            at_end: columns.iter().map(|&c| self.at_end[c]).collect(),
        }
    }

    fn lines(&self) -> impl Iterator<Item = &Vec<String>> {
        std::iter::once(&self.head).chain(&self.rows)
    }

    /// The table as a CSV file (RFC 4180), with `separator` between two cells. It starts with a
    /// byte order mark: Excel reads a file without one in the machine's old code page, and "Giá"
    /// is "GiÃ¡" there; Numbers and every reader of `utf-8-sig` pass over it.
    pub fn csv(&self, separator: char) -> String {
        let mut out = String::from("\u{feff}");
        for line in self.lines() {
            for (i, cell) in line.iter().enumerate() {
                if i > 0 {
                    out.push(separator);
                }
                let cell = harmless(cell.as_str().into());
                // Both marks: the file may be read on a machine that looks for the other one, and
                // what follows it there must not be a cell.
                if cell.contains(['"', ',', ';', '\n', '\r']) {
                    out.push('"');
                    out.push_str(&cell.replace('"', "\"\""));
                    out.push('"');
                } else {
                    out.push_str(&cell);
                }
            }
            out.push_str("\r\n");
        }
        out
    }

    /// The table as text, a tab between two cells. A spreadsheet runs a pasted formula as it does
    /// one in a file, and takes the quotes off a cell that starts with one.
    pub fn tabbed(&self) -> String {
        fn words(cell: &str) -> Cow<'_, str> {
            let cell = harmless(on_one_line(cell));
            if cell.starts_with('"') {
                format!("\"{}\"", cell.replace('"', "\"\"")).into()
            } else {
                cell
            }
        }
        let line = |cells: &Vec<String>| {
            let cells: Vec<_> = cells.iter().map(|c| words(c)).collect();
            cells.join("\t")
        };
        self.lines().map(line).collect::<Vec<_>>().join("\n")
    }

    /// The table as HTML, its words escaped. It names its encoding, as nothing else on the
    /// pasteboard does.
    pub fn html(&self) -> String {
        let mut out = String::from("<meta charset=\"utf-8\"><table>");
        for (i, line) in self.lines().enumerate() {
            let tag = if i == 0 { "th" } else { "td" };
            out.push_str("<tr>");
            for cell in line {
                out.push_str(&format!("<{tag}>"));
                for c in harmless(on_one_line(cell)).chars() {
                    match c {
                        '&' => out.push_str("&amp;"),
                        '<' => out.push_str("&lt;"),
                        '>' => out.push_str("&gt;"),
                        '"' => out.push_str("&quot;"),
                        c => out.push(c),
                    }
                }
                out.push_str(&format!("</{tag}>"));
            }
            out.push_str("</tr>");
        }
        out.push_str("</table>");
        out
    }
}
