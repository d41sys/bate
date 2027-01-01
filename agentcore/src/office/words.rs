//! A Word document from Markdown.

use super::{FONT, Look, Made, Package, RELATIONS, escaped, markdown};
use pulldown_cmark::{Alignment, Event, HeadingLevel, Tag, TagEnd};
use serde_json::Value;
use std::fmt::Write as _;

const SPACE: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";
/// How many levels a list has in Word.
const LEVELS: usize = 9;
/// The list of points, and the numbered list that every numbered one is a copy of.
const POINTS: usize = 1;
/// The width between the margins of an A4 page, in twentieths of a point.
const WIDTH: usize = 9026;

/// What `word/_rels/document.xml.rels` begins with: the links follow.
const OWN: [(&str, &str); 2] = [("styles", "styles.xml"), ("numbering", "numbering.xml")];

pub fn make(title: Option<&str>, text: &Value) -> Result<Made, String> {
    let text = text.as_str().ok_or("`text` must be a string (Markdown)")?;
    if text.trim().is_empty() {
        return Err("`text` is empty".into());
    }
    let mut body = Body::default();
    if let Some(title) = title {
        body.look_of(title, Look::default());
        let side = body.side();
        body.paragraph("Title", side);
    }
    for event in markdown(text) {
        body.take(event);
    }
    body.end();
    let mut package = Package::new("word/document.xml", title);
    package.part(
        "word/document.xml",
        &format!("{TYPE}.document.main+xml"),
        format!(
            r#"<w:document xmlns:w="{SPACE}" xmlns:r="{RELATIONS}"><w:body>{}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>"#,
            body.out
        ),
    );
    let mut to: Vec<(&str, String)> = OWN.map(|(kind, name)| (kind, name.to_owned())).to_vec();
    to.extend(body.links.iter().map(|url| ("hyperlink", url.clone())));
    package.relations("word/document.xml", &to);
    package.part("word/styles.xml", &format!("{TYPE}.styles+xml"), styles());
    package.part(
        "word/numbering.xml",
        &format!("{TYPE}.numbering+xml"),
        numbering(&body.starts),
    );
    let words = match title {
        Some(title) => format!("{title}\n\n{text}"),
        None => text.to_owned(),
    };
    Ok(Made {
        holds: format!("{} words", text.split_whitespace().count()),
        bytes: package.zipped()?,
        words,
    })
}

#[derive(Default)]
struct Body {
    out: String,
    /// The pieces of the paragraph that is being written.
    runs: String,
    look: Look,
    links: Vec<String>,
    /// The lists that are open, by number.
    lists: Vec<usize>,
    /// What each numbered list starts at; they are the lists after the points.
    starts: Vec<u64>,
    /// The next paragraph is the first of its item, and gets its mark.
    marked: bool,
    quotes: usize,
    heading: Option<usize>,
    code: bool,
    table: Option<Table>,
    linked: bool,
    /// What the first letter of the paragraph says (`from_right`).
    from_right: Option<bool>,
}

#[derive(Default)]
struct Table {
    columns: Vec<Alignment>,
    rows: String,
    row: String,
    at: usize,
    head: bool,
}

impl Body {
    fn take(&mut self, event: Event) {
        if self.look.take(&event) {
            return;
        }
        match event {
            Event::Text(words) | Event::Html(words) | Event::InlineHtml(words) => {
                self.look_of(&words, self.look);
            }
            Event::Code(words) => self.look_of(
                &words,
                Look {
                    code: true,
                    ..self.look
                },
            ),
            Event::SoftBreak => self.look_of(" ", self.look),
            Event::HardBreak => self.runs.push_str("<w:r><w:br/></w:r>"),
            Event::TaskListMarker(done) => {
                self.look_of(if done { "☑ " } else { "☐ " }, Look::default());
            }
            Event::Rule => {
                self.end();
                self.out.push_str(r#"<w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="4" w:space="1" w:color="BFBFBF"/></w:pBdr></w:pPr></w:p>"#);
            }
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.stop(tag),
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Heading { level, .. } => {
                self.end();
                self.heading = Some(match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    _ => 4,
                });
            }
            Tag::BlockQuote(_) => {
                self.end();
                self.quotes += 1;
            }
            Tag::CodeBlock(_) => {
                self.end();
                self.code = true;
            }
            Tag::List(first) => {
                // The words of the item it is in come before it.
                self.end();
                self.lists.push(match first {
                    None => POINTS,
                    Some(first) => {
                        self.starts.push(first);
                        POINTS + self.starts.len()
                    }
                });
            }
            Tag::Item => {
                self.end();
                self.marked = true;
            }
            Tag::Table(columns) => {
                self.end();
                self.table = Some(Table {
                    columns,
                    ..Table::default()
                });
            }
            Tag::TableHead => {
                if let Some(table) = &mut self.table {
                    table.head = true;
                }
            }
            Tag::Link { dest_url, .. } => {
                let web = ["https://", "http://", "mailto:"];
                if web.iter().any(|w| dest_url.starts_with(w)) {
                    self.links.push(dest_url.to_string());
                    let _ = write!(
                        self.runs,
                        r#"<w:hyperlink r:id="rId{}">"#,
                        OWN.len() + self.links.len()
                    );
                    self.linked = true;
                }
            }
            _ => {}
        }
    }

    fn stop(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.end(),
            TagEnd::Heading(_) => {
                self.end();
                self.heading = None;
            }
            TagEnd::BlockQuote(_) => {
                self.end();
                self.quotes = self.quotes.saturating_sub(1);
            }
            TagEnd::CodeBlock => self.code = false,
            TagEnd::Item => {
                // An item with nothing in it has its mark all the same.
                if self.marked {
                    self.close();
                }
                self.end();
            }
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::Link if std::mem::take(&mut self.linked) => {
                self.runs.push_str("</w:hyperlink>");
            }
            TagEnd::TableCell => self.cell(),
            TagEnd::TableHead | TagEnd::TableRow => self.row(),
            TagEnd::Table => self.table(),
            _ => {}
        }
    }

    /// Words of one look, added to the paragraph; in a block of code each line is one of its own.
    fn look_of(&mut self, words: &str, look: Look) {
        if self.code {
            for line in words.lines() {
                self.run(line, Look::default());
                self.close();
            }
        } else {
            self.run(words, look);
        }
    }

    fn run(&mut self, words: &str, look: Look) {
        if words.is_empty() {
            return;
        }
        self.runs.push_str("<w:r>");
        let mut set = String::new();
        if self.linked {
            set.push_str(r#"<w:rStyle w:val="Hyperlink"/>"#);
        }
        if look.code {
            set.push_str(
                r#"<w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/>"#,
            );
        }
        for (on, mark) in [
            (look.bold, "<w:b/><w:bCs/>"),
            (look.italic, "<w:i/><w:iCs/>"),
            (look.struck, "<w:strike/>"),
        ] {
            if on {
                set.push_str(mark);
            }
        }
        let right = super::from_right(words);
        self.from_right = self.from_right.or(right);
        if right == Some(true) {
            set.push_str("<w:rtl/>");
        }
        if !set.is_empty() {
            let _ = write!(self.runs, "<w:rPr>{set}</w:rPr>");
        }
        for (i, piece) in words.split('\t').enumerate() {
            if i > 0 {
                self.runs.push_str("<w:tab/>");
            }
            if !piece.is_empty() {
                let _ = write!(
                    self.runs,
                    r#"<w:t xml:space="preserve">{}</w:t>"#,
                    escaped(piece)
                );
            }
        }
        self.runs.push_str("</w:r>");
    }

    /// Ends the paragraph that is being written, if one is.
    fn end(&mut self) {
        if !self.runs.is_empty() && self.table.is_none() {
            self.close();
        }
    }

    /// Writes the paragraph with what it stands in: a heading, a list, a quotation, code.
    fn close(&mut self) {
        let level = self.lists.len().min(LEVELS);
        let side = self.side();
        let mut set = String::new();
        if let (true, Some(list)) = (std::mem::take(&mut self.marked), self.lists.last()) {
            let _ = write!(
                set,
                r#"<w:numPr><w:ilvl w:val="{}"/><w:numId w:val="{list}"/></w:numPr>{side}"#,
                level - 1
            );
        } else if level > 0 {
            let _ = write!(set, r#"{side}<w:ind w:left="{}"/>"#, level * 360);
        } else {
            set.push_str(side);
        }
        match self.heading {
            Some(level) => self.paragraph(&format!("Heading{level}"), &set),
            None if self.code => self.paragraph("Code", &set),
            None if self.quotes > 0 => self.paragraph("Quote", &set),
            None if level > 0 => self.paragraph("ListParagraph", &set),
            None => self.paragraph("", &set),
        }
    }

    /// That the paragraph that ends is read from the right, when it is.
    fn side(&mut self) -> &'static str {
        match self.from_right.take() {
            Some(true) => "<w:bidi/>",
            _ => "",
        }
    }

    fn paragraph(&mut self, style: &str, set: &str) {
        let style = match style {
            "" => String::new(),
            style => format!(r#"<w:pStyle w:val="{style}"/>"#),
        };
        let runs = std::mem::take(&mut self.runs);
        let _ = write!(self.out, "<w:p><w:pPr>{style}{set}</w:pPr>{runs}</w:p>");
    }

    fn cell(&mut self) {
        let runs = std::mem::take(&mut self.runs);
        let right = self.side();
        let Some(table) = &mut self.table else {
            return;
        };
        let side = match table.columns.get(table.at) {
            Some(Alignment::Center) => r#"<w:jc w:val="center"/>"#,
            Some(Alignment::Right) => r#"<w:jc w:val="right"/>"#,
            _ => "",
        };
        let (fill, style) = match table.head {
            true => (
                r#"<w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/>"#,
                "TableHead",
            ),
            false => ("", "TableText"),
        };
        let width = WIDTH / table.columns.len().max(1);
        let _ = write!(
            table.row,
            r#"<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>{fill}</w:tcPr><w:p><w:pPr><w:pStyle w:val="{style}"/>{right}{side}</w:pPr>{runs}</w:p></w:tc>"#
        );
        table.at += 1;
    }

    fn row(&mut self) {
        let Some(table) = &mut self.table else {
            return;
        };
        let head = match std::mem::take(&mut table.head) {
            true => "<w:tblHeader/>",
            false => "",
        };
        let cells = std::mem::take(&mut table.row);
        let _ = write!(
            table.rows,
            "<w:tr><w:trPr><w:cantSplit/>{head}</w:trPr>{cells}</w:tr>"
        );
        table.at = 0;
    }

    fn table(&mut self) {
        let Some(table) = self.table.take() else {
            return;
        };
        let columns = table.columns.len().max(1);
        let grid = format!(r#"<w:gridCol w:w="{}"/>"#, WIDTH / columns).repeat(columns);
        let line = |side: &str| {
            format!(r#"<w:{side} w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/>"#)
        };
        // Word wants a paragraph between two tables and after the last: a low one, as the space.
        let _ = write!(
            self.out,
            r#"<w:tbl><w:tblPr><w:tblW w:w="5000" w:type="pct"/><w:tblBorders>{}{}{}</w:tblBorders><w:tblCellMar><w:top w:w="60" w:type="dxa"/><w:left w:w="100" w:type="dxa"/><w:bottom w:w="60" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid>{grid}</w:tblGrid>{}</w:tbl><w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="160" w:lineRule="exact"/></w:pPr></w:p>"#,
            line("top"),
            line("bottom"),
            line("insideH"),
            table.rows
        );
    }
}

/// The looks a paragraph can have, in Word's own names, so that its outline and its list of
/// contents know the headings.
fn styles() -> String {
    let mut out = format!(
        // The letters stand in `Normal` too: Quick Look and TextEdit do not read the defaults.
        r#"<w:styles xmlns:w="{SPACE}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{FONT}" w:hAnsi="{FONT}" w:eastAsia="{FONT}" w:cs="{FONT}"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="140" w:line="276" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:rPr><w:rFonts w:ascii="{FONT}" w:hAnsi="{FONT}" w:eastAsia="{FONT}" w:cs="{FONT}"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/></w:style><w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>"#
    );
    let mut style = |id: &str, name: &str, paragraph: &str, letters: &str| {
        let _ = write!(
            out,
            r#"<w:style w:type="paragraph" w:styleId="{id}"><w:name w:val="{name}"/><w:basedOn w:val="Normal"/><w:pPr>{paragraph}</w:pPr><w:rPr>{letters}</w:rPr></w:style>"#
        );
    };
    style(
        "Title",
        "Title",
        r#"<w:spacing w:after="240" w:line="240" w:lineRule="auto"/>"#,
        r#"<w:b/><w:bCs/><w:sz w:val="48"/><w:szCs w:val="48"/>"#,
    );
    for (level, size, before) in [(1, 32, 360), (2, 26, 280), (3, 23, 220), (4, 22, 200)] {
        style(
            &format!("Heading{level}"),
            &format!("heading {level}"),
            &format!(
                r#"<w:keepNext/><w:keepLines/><w:spacing w:before="{before}" w:after="100"/><w:outlineLvl w:val="{}"/>"#,
                level - 1
            ),
            &format!(r#"<w:b/><w:bCs/><w:sz w:val="{size}"/><w:szCs w:val="{size}"/>"#),
        );
    }
    style(
        "ListParagraph",
        "List Paragraph",
        // No gap between the points of a list, and the usual one after the last.
        r#"<w:spacing w:after="140"/><w:contextualSpacing/>"#,
        "",
    );
    style(
        "Quote",
        "Quote",
        r#"<w:pBdr><w:left w:val="single" w:sz="12" w:space="10" w:color="BFBFBF"/></w:pBdr><w:ind w:left="280"/>"#,
        r#"<w:color w:val="595959"/>"#,
    );
    style(
        "Code",
        "Code",
        r#"<w:shd w:val="clear" w:color="auto" w:fill="F5F5F5"/><w:spacing w:after="140" w:line="240" w:lineRule="auto"/><w:contextualSpacing/>"#,
        r#"<w:rFonts w:ascii="Courier New" w:hAnsi="Courier New" w:cs="Courier New"/><w:sz w:val="19"/><w:szCs w:val="19"/>"#,
    );
    let close = r#"<w:spacing w:after="0" w:line="252" w:lineRule="auto"/>"#;
    style(
        "TableText",
        "Table Text",
        close,
        r#"<w:sz w:val="20"/><w:szCs w:val="20"/>"#,
    );
    style(
        "TableHead",
        "Table Head",
        &format!("<w:keepNext/>{close}"),
        r#"<w:b/><w:bCs/><w:sz w:val="20"/><w:szCs w:val="20"/>"#,
    );
    out.push_str("</w:styles>");
    out
}

/// The list of points and the numbered lists, each of which starts where its first item says.
fn numbering(starts: &[u64]) -> String {
    let mut out = format!(r#"<w:numbering xmlns:w="{SPACE}">"#);
    for numbered in [false, true] {
        let _ = write!(
            out,
            r#"<w:abstractNum w:abstractNumId="{}"><w:multiLevelType w:val="hybridMultilevel"/>"#,
            usize::from(numbered)
        );
        for level in 0..LEVELS {
            let (format, mark) = match (numbered, level % 3) {
                (false, 0) => ("bullet", "•".to_owned()),
                (false, 1) => ("bullet", "–".to_owned()),
                (false, _) => ("bullet", "▪".to_owned()),
                (true, 0) => ("decimal", format!("%{}.", level + 1)),
                (true, 1) => ("lowerLetter", format!("%{}.", level + 1)),
                (true, _) => ("lowerRoman", format!("%{}.", level + 1)),
            };
            let _ = write!(
                out,
                r#"<w:lvl w:ilvl="{level}"><w:start w:val="1"/><w:numFmt w:val="{format}"/><w:lvlText w:val="{mark}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{}" w:hanging="360"/></w:pPr></w:lvl>"#,
                (level + 1) * 360
            );
        }
        out.push_str("</w:abstractNum>");
    }
    let _ = write!(
        out,
        r#"<w:num w:numId="{POINTS}"><w:abstractNumId w:val="0"/></w:num>"#
    );
    for (i, start) in starts.iter().enumerate() {
        let id = POINTS + 1 + i;
        let _ = write!(out, r#"<w:num w:numId="{id}"><w:abstractNumId w:val="1"/>"#);
        for level in 0..LEVELS {
            let _ = write!(
                out,
                r#"<w:lvlOverride w:ilvl="{level}"><w:startOverride w:val="{}"/></w:lvlOverride>"#,
                start.min(&1_000_000)
            );
        }
        out.push_str("</w:num>");
    }
    out.push_str("</w:numbering>");
    out
}
