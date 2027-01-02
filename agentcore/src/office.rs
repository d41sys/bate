//! Word, Excel and PowerPoint files from a plain description, for the `write_document` tool (see
//! "Documents it makes" in `PROTOCOL.md`). One look for all three: Arial, black on white, a grey
//! head row. Nothing in such a file runs or is fetched when it is opened: no macro, no picture, no
//! link to another file; a link in a Word document is words with an address, which the reader may
//! press.
//!
//! An Office program offers to "repair" a file it finds a mistake in, so what is asked for and
//! cannot be written right is refused, in words the model can act on.

mod sheets;
mod slides;
mod words;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use std::path::Path;

/// The font of all three: on a Mac and on Windows, with the letters of most languages.
const FONT: &str = "Arial";
const DECLARATION: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Word,
    Excel,
    PowerPoint,
}

impl Kind {
    pub fn of(path: &Path) -> Option<Kind> {
        Some(
            match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
                "docx" => Kind::Word,
                "xlsx" => Kind::Excel,
                "pptx" => Kind::PowerPoint,
                _ => return None,
            },
        )
    }

    /// The argument its content is in.
    fn content(self) -> &'static str {
        match self {
            Kind::Word => "text",
            Kind::Excel => "sheets",
            Kind::PowerPoint => "slides",
        }
    }
}

/// A file as it is to be written, and its words, to show who is asked about it.
pub struct Made {
    pub bytes: Vec<u8>,
    pub words: String,
    /// What is in it, for the model: "3 sheets".
    pub holds: String,
}

/// The file that `args` of `write_document` describe, for `path`.
pub fn make(path: &Path, args: &Map<String, Value>) -> Result<Made, String> {
    let kind = Kind::of(path)
        .ok_or("`path` must end in .docx, .xlsx or .pptx; `write` makes any other file")?;
    for other in [Kind::Word, Kind::Excel, Kind::PowerPoint] {
        if other != kind && args.contains_key(other.content()) {
            return Err(format!(
                "`{}` is not for this kind of file: it takes `{}`",
                other.content(),
                kind.content()
            ));
        }
    }
    let content = args
        .get(kind.content())
        .ok_or_else(|| format!("give what is in the file as `{}`", kind.content()))?;
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty());
    match kind {
        Kind::Word => words::make(title, content),
        Kind::Excel => sheets::make(title, content),
        Kind::PowerPoint => slides::make(title, content),
    }
}

/// XML has no way to hold most control characters.
fn allowed(c: char) -> bool {
    matches!(c, '\t' | '\n' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

/// The places in `text` of a workbook where a letter is written by its number, as in `_x0028_` for `(`.
/// Excel reads the letter.
pub fn numbered(text: &str) -> impl Iterator<Item = usize> {
    (text.match_indices('_').map(|(at, _)| at)).filter(|at| {
        let after = text.as_bytes()[at + 1..].first_chunk::<6>();
        after.is_some_and(|[x, hex @ .., end]| {
            matches!(x, b'x' | b'X') && *end == b'_' && hex.iter().all(u8::is_ascii_hexdigit)
        })
    })
}

/// `text` inside an element or an attribute, without what a file cannot hold.
fn escaped(text: &str) -> Cow<'_, str> {
    if text.chars().all(allowed) {
        return quick_xml::escape::escape(text);
    }
    let text: String = text.chars().filter(|c| allowed(*c)).collect();
    Cow::Owned(quick_xml::escape::escape(&text).into_owned())
}

/// Whether `text` is read from the right, as Arabic and Hebrew are: its first letter says. `None`
/// when it has none.
fn from_right(text: &str) -> Option<bool> {
    text.chars().find(|c| c.is_alphabetic()).map(
        |c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}'),
    )
}

/// The parts of a file, in the order they are written.
struct Package {
    parts: Vec<(String, String)>,
    types: String,
}

impl Package {
    /// A package whose first part is `main`, of `kind`.
    fn new(main: &str, title: Option<&str>) -> Package {
        let mut package = Package {
            parts: Vec::new(),
            types: String::new(),
        };
        package.relations(
            "",
            &[
                ("officeDocument", main.to_owned()),
                ("core", "docProps/core.xml".to_owned()),
            ],
        );
        let title = title.map_or(String::new(), |t| {
            format!("<dc:title>{}</dc:title>", escaped(t))
        });
        package.part(
            "docProps/core.xml",
            "application/vnd.openxmlformats-package.core-properties+xml",
            format!(r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">{title}</cp:coreProperties>"#),
        );
        package
    }

    fn part(&mut self, name: &str, kind: &str, xml: String) {
        let _ = write!(
            self.types,
            r#"<Override PartName="/{name}" ContentType="{kind}"/>"#
        );
        self.parts
            .push((name.to_owned(), format!("{DECLARATION}{xml}")));
    }

    /// What the part `of` names by `rId1`, `rId2`, and so on. An address of the web is a link.
    fn relations(&mut self, of: &str, to: &[(&str, String)]) {
        let mut xml = format!(
            r#"{DECLARATION}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#
        );
        for (i, (kind, target)) in to.iter().enumerate() {
            let (kind, mode) = match *kind {
                "core" => (
                    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties".to_owned(),
                    "",
                ),
                "hyperlink" => (format!("{RELATIONS}/hyperlink"), r#" TargetMode="External""#),
                kind => (format!("{RELATIONS}/{kind}"), ""),
            };
            let _ = write!(
                xml,
                r#"<Relationship Id="rId{}" Type="{kind}" Target="{}"{mode}/>"#,
                i + 1,
                escaped(target)
            );
        }
        xml.push_str("</Relationships>");
        let (folder, name) = of.rsplit_once('/').unwrap_or(("", of));
        let folder = match folder {
            "" => String::new(),
            folder => format!("{folder}/"),
        };
        self.parts.push((format!("{folder}_rels/{name}.rels"), xml));
    }

    fn zipped(self) -> Result<Vec<u8>, String> {
        let types = format!(
            r#"{DECLARATION}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>{}</Types>"#,
            self.types
        );
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let first = ("[Content_Types].xml".to_owned(), types);
        for (name, xml) in std::iter::once(first).chain(self.parts) {
            zip.start_file(name, options).map_err(|e| e.to_string())?;
            zip.write_all(xml.as_bytes()).map_err(|e| e.to_string())?;
        }
        let done = zip.finish().map_err(|e| e.to_string())?;
        Ok(done.into_inner())
    }
}

/// How words look beside those around them.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Look {
    bold: bool,
    italic: bool,
    struck: bool,
    code: bool,
}

impl Look {
    /// Takes in an event that changes the look; false: it is of something else.
    fn take(&mut self, event: &Event) -> bool {
        let (look, on) = match event {
            Event::Start(Tag::Strong) => (&mut self.bold, true),
            Event::End(TagEnd::Strong) => (&mut self.bold, false),
            Event::Start(Tag::Emphasis) => (&mut self.italic, true),
            Event::End(TagEnd::Emphasis) => (&mut self.italic, false),
            Event::Start(Tag::Strikethrough) => (&mut self.struck, true),
            Event::End(TagEnd::Strikethrough) => (&mut self.struck, false),
            _ => return false,
        };
        *look = on;
        true
    }
}

fn markdown(text: &str) -> Parser<'_> {
    Parser::new_ext(
        text,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS,
    )
}

/// The words of one line or cell with the marks for bold, italic and code taken as such. What
/// Markdown would make of the line as a whole (a list, a heading) stays as it was written.
fn inline(text: &str) -> Vec<(String, Look)> {
    // Words before it keep the line's own start from being a mark.
    const BEFORE: &str = "x ";
    let text = text.trim().replace(['\r', '\n'], " ");
    let mut out: Vec<(String, Look)> = Vec::new();
    let mut look = Look::default();
    for event in markdown(&format!("{BEFORE}{text}")) {
        if look.take(&event) {
            continue;
        }
        let (words, look) = match &event {
            Event::Text(words) | Event::Html(words) | Event::InlineHtml(words) => (words, look),
            Event::Code(words) => (words, Look { code: true, ..look }),
            _ => continue,
        };
        match out.last_mut() {
            Some((last, of)) if *of == look => last.push_str(words),
            _ => out.push((words.to_string(), look)),
        }
    }
    if let Some((first, _)) = out.first_mut() {
        first.drain(..BEFORE.len().min(first.len()));
    }
    out.retain(|(words, _)| !words.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document;
    use serde_json::json;

    /// What `read` says of the file that `args` make.
    fn read_back(name: &str, args: Value) -> String {
        let made = made(name, args).unwrap();
        // To look at them, and to hold them against the published schemas.
        if let Some(folder) = std::env::var_os("OFFICE_OUT") {
            std::fs::write(Path::new(&folder).join(name), &made.bytes).unwrap();
        }
        let kind = document::kind(Path::new(name), &made.bytes[..8]).unwrap();
        let text = document::extract(kind, &made.bytes).unwrap();
        text.split_once('\n').unwrap().1.to_owned()
    }

    fn made(name: &str, args: Value) -> Result<Made, String> {
        make(Path::new(name), args.as_object().unwrap())
    }

    fn refused(name: &str, args: Value) -> String {
        made(name, args).err().expect("it is refused")
    }

    const ODD: &str = "a < b & \"c\" 😀 Tiếng Việt 漢字";

    #[test]
    fn a_word_document_gives_its_words_back() {
        let text = format!(
            "# Plan\n\nFirst **bold** and *slanted* and `code`, [a page](https://example.com/?a=1&b=2).\n\n- one\n- two\n  1. inner\n\n     more of it\n  2. last\n- [x] done\n\n| Item | Cost |\n|:--|--:|\n| {ODD} | 12 |\n| **b** | 3 |\n\n> said\n\n```\nlet a = 1;\n\tlet b;\n```\n\n---\n\n{ODD}\n"
        );
        let read = read_back("a.docx", json!({"title": "Trees & co", "text": text}));
        for line in [
            "Trees & co",
            "Plan",
            "First bold and slanted and code, a page.",
            "one",
            "inner",
            "more of it",
            "☑ done",
            "Item\tCost",
            &format!("{ODD}\t12"),
            "said",
            "let a = 1;",
            "\tlet b;",
            ODD,
        ] {
            assert!(
                read.lines().any(|l| l.trim_end_matches(' ') == line),
                "{line:?} in\n{read}"
            );
        }
        // Of an address that is not of the web, only the words are there.
        let made = made("a.docx", json!({"text": "[x](file:///etc/passwd) \u{1}y"})).unwrap();
        assert!(!made.bytes.windows(6).any(|w| w == b"passwd"));
        assert!(refused("a.docx", json!({"text": "  \n"})).contains("empty"));
    }

    #[test]
    fn a_workbook_gives_its_cells_back_with_dates_and_formulas() {
        let read = read_back(
            "a.xlsx",
            json!({"sheets": [
                {"name": "Costs", "formats": [null, null, "#,##0 ₫", "0.0%"], "rows": [
                    ["Item", "When", "Cost", "Part"],
                    [ODD, "2026-03-05", 1200000, 0.25],
                    ["ma_x0041_x0042_b", "2026-03-05 14:30", "1500", "12.5%"],
                    ["three", null, true, "'=no"],
                    ["00123", "1,200", -1.5, "1E5"],
                    ["Sum", null, "=SUM(C2:C3)", "=IFS(C2>1, \"a, b\", TRUE, 2)"],
                ]},
                {"name": "It's two", "rows": [["=Costs!C6*2", "='It''s two'!A1"]]},
            ]}),
        );
        let wanted = format!(
            "[sheet: Costs]\nrow 1: Item\tWhen\tCost\tPart\nrow 2: {ODD}\t2026-03-05\t1200000\t0.25\nrow 3: ma_x0041_x0042_b\t2026-03-05 14:30\t1500\t0.125\nrow 4: three\t\tTRUE\t=no\nrow 5: 00123\t1200\t-1.5\t1E5\nrow 6: Sum\t\t=SUM(C2:C3)\t=IFS(C2>1, \"a, b\", TRUE, 2)\n[sheet: It's two]\nrow 1: ='Costs'!C6*2\t='It''s two'!A1\n"
        );
        assert_eq!(read, wanted);
    }

    #[test]
    fn what_a_spreadsheet_would_ask_to_repair_or_fetch_is_refused() {
        for (formula, why) in [
            ("=SUM(A1:A2", "parenthesis"),
            ("=\"a", "quote"),
            ("=SUM(A1;A2)", "comma"),
            ("=Other!A1", "no sheet named Other"),
            ("='C:/x/[b.xlsx]S'!A1", "another file"),
            ("=[1]S!A1", "another file"),
            ("=WEBSERVICE(\"https://x.example\")", "WEBSERVICE"),
            ("=WEBSERVICE  (\"https://x.example\")", "WEBSERVICE"),
            ("=WEBSERVICE\n\u{a0} (\"https://x.example\")", "WEBSERVICE"),
            ("=_xlfn.WEBSERVICE\u{1}(\"https://x.example\")", "cannot be"),
            (
                "=_xlfn.WEBSERVICE_x0028_\"https://x.example\"_x0029_",
                "written as itself",
            ),
            (
                "=\"_x0022_&_xlfn.WEBSERVICE(B2)&_x0022_\"",
                "written as itself",
            ),
            ("=IF(A1> =1,1,2)", "nothing before"),
            ("=IF(A1<>=1,1,2)", "nothing before"),
            ("=SUM\u{200b}(A1:A2)", "no meaning"),
            ("=A1\u{ff0b}A2", "no meaning"),
            ("=WEBSERVICE\u{fffe}(\"https://x.example\")", "cannot be"),
            ("=\"a\u{1}\"&A1", "cannot be"),
            ("=A1:(A2)", "no place after"),
            ("=INDIRECT(\"A1\")", "INDIRECT"),
            ("=SUM(Jan:Dec!B2)", "one by one"),
            ("=cmd|' /C calc'!A0", "`|`"),
            ("=FILTER(A1:A2,B1:B2>1)", "FILTER"),
            ("=A1+", "ends"),
            ("=_xlfn.WEBSERVICE(\"https://x.example\")", "WEBSERVICE"),
            ("=_XLFN._xlws.FILTER(A1:A2,B1:B2>1)", "FILTER"),
            ("=IF(A1==\"x\",1,2)", "before"),
            ("=\"a\" \"b\"", "missing"),
            ("=NOSUCH(A1)", "NOSUCH"),
            ("=", "empty"),
        ] {
            let said = refused(
                "a.xlsx",
                json!({"sheets": [{"rows": [["x"], [1, formula]]}]}),
            );
            assert!(
                said.contains("B2") && said.contains(why),
                "{formula}: {said}"
            );
        }
        for (sheets, why) in [
            (json!([]), "at least one"),
            (json!([{"name": "a/b", "rows": [[1]]}]), "name"),
            (
                json!([{"name": "A", "rows": [[1]]}, {"name": "a", "rows": [[1]]}]),
                "two sheets",
            ),
            (json!([{"rows": [[{"a": 1}]]}]), "A1"),
        ] {
            let said = refused("a.xlsx", json!({"sheets": sheets}));
            assert!(said.contains(why), "{said}");
        }
    }

    #[test]
    fn a_workbook_holds_numbers_and_formulas_as_excel_reads_them() {
        let made = made(
            "a.xlsx",
            json!({"sheets": [
                {"name": "2025", "rows": [["ma_x0041_b"], [1234567890123456789i64, 123456789012i64, "123456789012"]]},
                {"name": "Q1", "formats": ["#,##0 \"AED\""], "rows": [["x"], [
                    "=2025!B2+Q1!A1", "=SUM(IF(A2:A9=\"x\",B2:B9))", "=_xlfn.T.INV.2T(0.1,2)", "=SUM(A2:A9)",
                    "=SUM(1/COUNTIF(A2:A9,A2:A9))", "=SUM(LEN(A2:A9))", "=SUM  (A2:A9,\u{a0}1)",
                    "=COUNTIFS(A2:A9,\"x\",B2:B9,1)", "=SUM(A2:A9%)", "=IF(A2<>B2,A2>=1,A2<=1)", "=VLOOKUP(A2,A2:B9,2)", "=NETWORKDAYS.INTL(A2,B2,1,A3:A9)",
                ]]},
            ]}),
        )
        .unwrap();
        let part = |name: &str| {
            let mut zip = zip::ZipArchive::new(Cursor::new(&made.bytes)).unwrap();
            let mut text = String::new();
            std::io::Read::read_to_string(&mut zip.by_name(name).unwrap(), &mut text).unwrap();
            text
        };
        assert!(part("xl/workbook.xml").contains("<bookViews><workbookView/></bookViews><sheets>"));
        let first = part("xl/worksheets/sheet1.xml");
        assert!(first.contains(">1234567890123456789</t>"), "{first}");
        assert!(first.contains(">ma_x005F_x0041_b</t>"), "{first}");
        assert_eq!(first.matches("<v>123456789012</v>").count(), 2, "{first}");
        let second = part("xl/worksheets/sheet2.xml").replace("&apos;", "'");
        for formula in [
            "<f>'2025'!B2+'Q1'!A1</f>",
            r#"<f t="array" ref="B2">SUM(IF(A2:A9=&quot;x&quot;,B2:B9))</f>"#,
            "<f>_xlfn.T.INV.2T(0.1,2)</f>",
            "<f>SUM(A2:A9)</f>",
            r#"<f t="array" ref="E2">SUM(1/COUNTIF(A2:A9,A2:A9))</f>"#,
            r#"<f t="array" ref="F2">SUM(LEN(A2:A9))</f>"#,
            "<f>SUM(A2:A9, 1)</f>",
            "<f>COUNTIFS(A2:A9,&quot;x&quot;,B2:B9,1)</f>",
            r#"<f t="array" ref="I2">SUM(A2:A9%)</f>"#,
            "<f>IF(A2&lt;&gt;B2,A2&gt;=1,A2&lt;=1)</f>",
            "<f>VLOOKUP(A2,A2:B9,2)</f>",
            "<f>NETWORKDAYS.INTL(A2,B2,1,A3:A9)</f>",
        ] {
            assert!(second.contains(formula), "{formula}: {second}");
        }
        let said = refused(
            "a.xlsx",
            json!({"sheets": [{"formats": ["#,##0 AED"], "rows": [[1]]}]}),
        );
        assert!(said.contains("number format"), "{said}");
    }

    #[test]
    fn a_presentation_gives_its_slides_back_and_refuses_what_does_not_fit() {
        let read = read_back(
            "a.pptx",
            json!({"slides": [
                {"title": "Orchard", "subtitle": ODD},
                {"title": "Plans", "points": ["**Plums** first", "  then pears", "1. not a list"]},
                {"title": "Costs", "points": ["In euros"], "table": [["Tree", "Cost"], [ODD, 12], ["Plum"]]},
                {"title": "Table", "table": [["a", "b"]]},
            ]}),
        );
        assert_eq!(
            read,
            format!(
                "[slide 1]\nOrchard\n{ODD}\n[slide 2]\nPlans\nPlums first\nthen pears\n1. not a list\n[slide 3]\nCosts\nIn euros\nTree\tCost\n{ODD}\t12\nPlum\t\n[slide 4]\nTable\na\tb\n"
            )
        );
        let many: Vec<String> = (0..60).map(|i| format!("point {i}")).collect();
        let said = refused(
            "a.pptx",
            json!({"slides": [{"title": "x", "points": many}]}),
        );
        assert!(said.contains("slide 1") && said.contains("split"), "{said}");
        assert!(refused("a.pptx", json!({"slides": [{}]})).contains("slide 1"));
    }

    #[test]
    fn the_content_goes_with_the_kind_of_file() {
        assert!(refused("a.txt", json!({"text": "x"})).contains(".docx"));
        assert!(refused("a.docx", json!({"slides": []})).contains("`text`"));
        assert!(refused("a.xlsx", json!({})).contains("`sheets`"));
        assert_eq!(Kind::of(Path::new("A.DOCX")), Some(Kind::Word));
    }
}
