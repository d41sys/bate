//! A PowerPoint presentation from titles, points and tables.

use super::{FONT, Look, Made, Package, RELATIONS, escaped, inline};
use serde_json::Value;
use std::fmt::Write as _;

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const SPACE: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.presentationml";
const MAX_SLIDES: usize = 200;

/// A point of type in the units of a drawing.
const POINT: usize = 12_700;
/// A slide of 16:9, and its margins.
const SLIDE: (usize, usize) = (12_192_000, 6_858_000);
const LEFT: usize = 66 * POINT;
const WIDTH: usize = SLIDE.0 - 2 * LEFT;
const TITLE: Frame = Frame {
    y: 36 * POINT,
    h: 72 * POINT,
};
const BODY: Frame = Frame {
    y: 126 * POINT,
    h: 378 * POINT,
};
const GAP: usize = 18 * POINT;
/// What is left empty inside a cell, at the sides and over and under its words.
const CELL: (usize, usize) = (7 * POINT, 4 * POINT);
/// The sizes words are tried in until they fit, in points.
const SIZES: [usize; 5] = [24, 20, 18, 16, 14];
const TABLE_SIZES: [usize; 4] = [16, 14, 12, 11];

/// A band of the slide, as wide as the margins leave.
#[derive(Clone, Copy)]
struct Frame {
    y: usize,
    h: usize,
}

impl Frame {
    fn xml(self, tag: &str) -> String {
        format!(
            r#"<{tag}><a:off x="{LEFT}" y="{}"/><a:ext cx="{WIDTH}" cy="{}"/></{tag}>"#,
            self.y, self.h
        )
    }
}

/// The three layouts, in the order of their files: a title alone, a title over points, and a
/// title over what the slide brings itself.
#[derive(Clone, Copy)]
enum Layout {
    Opening = 1,
    Points = 2,
    Title = 3,
}

pub fn make(title: Option<&str>, slides: &Value) -> Result<Made, String> {
    let slides = slides.as_array().filter(|s| !s.is_empty());
    let slides = slides.ok_or("`slides` must be a list of at least one slide")?;
    if slides.len() > MAX_SLIDES {
        return Err(format!(
            "a presentation made here has at most {MAX_SLIDES} slides"
        ));
    }
    let mut words = String::new();
    let mut made = Vec::new();
    for (i, slide) in slides.iter().enumerate() {
        let _ = writeln!(words, "[slide {}]", i + 1);
        made.push(of_slide(slide, &mut words).map_err(|why| format!("slide {}: {why}", i + 1))?);
    }
    let first = slides[0]["title"].as_str().map(str::trim);
    let mut package = Package::new("ppt/presentation.xml", title.or(first));
    let listed: String = (0..made.len())
        .map(|i| format!(r#"<p:sldId id="{}" r:id="rId{}"/>"#, 256 + i, i + 2))
        .collect();
    package.part(
        "ppt/presentation.xml",
        &format!("{TYPE}.presentation.main+xml"),
        format!(
            r#"<p:presentation {}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{listed}</p:sldIdLst><p:sldSz cx="{}" cy="{}"/><p:notesSz cx="{}" cy="{}"/></p:presentation>"#,
            spaces(),
            SLIDE.0,
            SLIDE.1,
            SLIDE.1,
            SLIDE.0
        ),
    );
    let mut to = vec![("slideMaster", "slideMasters/slideMaster1.xml".to_owned())];
    to.extend((1..=made.len()).map(|i| ("slide", format!("slides/slide{i}.xml"))));
    package.relations("ppt/presentation.xml", &to);

    package.part(
        "ppt/slideMasters/slideMaster1.xml",
        &format!("{TYPE}.slideMaster+xml"),
        master(),
    );
    let mut to: Vec<(&str, String)> = (1..=3)
        .map(|i| ("slideLayout", format!("../slideLayouts/slideLayout{i}.xml")))
        .collect();
    to.push(("theme", "../theme/theme1.xml".to_owned()));
    package.relations("ppt/slideMasters/slideMaster1.xml", &to);
    package.part(
        "ppt/theme/theme1.xml",
        "application/vnd.openxmlformats-officedocument.theme+xml",
        theme(),
    );
    for layout in [Layout::Opening, Layout::Points, Layout::Title] {
        let name = format!("ppt/slideLayouts/slideLayout{}.xml", layout as usize);
        package.part(&name, &format!("{TYPE}.slideLayout+xml"), of_layout(layout));
        package.relations(
            &name,
            &[("slideMaster", "../slideMasters/slideMaster1.xml".to_owned())],
        );
    }
    for (i, (layout, xml)) in made.into_iter().enumerate() {
        let name = format!("ppt/slides/slide{}.xml", i + 1);
        package.part(&name, &format!("{TYPE}.slide+xml"), xml);
        let layout = format!("../slideLayouts/slideLayout{}.xml", layout as usize);
        package.relations(&name, &[("slideLayout", layout)]);
    }
    Ok(Made {
        holds: match slides.len() {
            1 => "1 slide".to_owned(),
            n => format!("{n} slides"),
        },
        bytes: package.zipped()?,
        words,
    })
}

fn spaces() -> String {
    format!(r#"xmlns:a="{DRAWING}" xmlns:r="{RELATIONS}" xmlns:p="{SPACE}""#)
}

fn of_slide(slide: &Value, words: &mut String) -> Result<(Layout, String), String> {
    let line = |key: &str| -> Result<&str, String> {
        match &slide[key] {
            Value::Null => Ok(""),
            Value::String(s) => Ok(s.trim()),
            _ => Err(format!("`{key}` must be a string")),
        }
    };
    let list = |key: &str| -> Result<&[Value], String> {
        match &slide[key] {
            Value::Null => Ok(&[]),
            Value::Array(list) => Ok(list),
            _ => Err(format!("`{key}` must be a list")),
        }
    };
    let (title, subtitle) = (line("title")?, line("subtitle")?);
    let (points, table) = (list("points")?, list("table")?);
    if title.is_empty() {
        return Err("it has no `title`".into());
    }
    let points: Vec<Point> = points.iter().map(Point::of).collect::<Result<_, _>>()?;
    let table = rows(table)?;
    for text in [title, subtitle] {
        if !text.is_empty() {
            let _ = writeln!(words, "{text}");
        }
    }
    for point in &points {
        let _ = writeln!(words, "{}{}", "  ".repeat(point.level), plain(&point.runs));
    }
    for row in &table {
        let cells: Vec<String> = row.iter().map(plain).collect();
        let _ = writeln!(words, "{}", cells.join("\t"));
    }

    let opening = points.is_empty() && table.is_empty();
    let (layout, kind) = match (opening, points.is_empty()) {
        (true, _) => (Layout::Opening, "ctrTitle"),
        (_, false) => (Layout::Points, "title"),
        (_, true) => (Layout::Title, "title"),
    };
    if !opening && !subtitle.is_empty() {
        return Err("a `subtitle` is for a slide with nothing else but its title".into());
    }
    let size = if opening { 40 } else { 30 };
    let most = if opening { 4 } else { 2 };
    if lines(letters(title), size, WIDTH) > most {
        return Err("its `title` is too long".into());
    }
    let mut shapes = placeholder(
        2,
        "Title",
        kind,
        None,
        None,
        &paragraph(0, None, &inline(title)),
    );
    if !subtitle.is_empty() {
        let text = paragraph(0, None, &inline(subtitle));
        shapes += &placeholder(3, "Subtitle", "subTitle", Some(1), None, &text);
    }
    let split = || "more than fits on one slide: split it in two".to_owned();
    let (of_points, of_table) = match (points.is_empty(), table.is_empty()) {
        (false, false) => {
            // The points take what they need, and the table the rest.
            let need = height(&points, SIZES[2]).min(BODY.h / 2);
            let h = need + 8 * POINT;
            (
                Frame { y: BODY.y, h },
                Frame {
                    y: BODY.y + h + GAP,
                    h: BODY.h - h - GAP,
                },
            )
        }
        _ => (BODY, BODY),
    };
    if !points.is_empty() {
        let size = (SIZES.into_iter())
            .filter(|size| table.is_empty() || *size <= SIZES[2])
            .find(|size| height(&points, *size) <= of_points.h)
            .ok_or_else(split)?;
        let text: String = (points.iter())
            .map(|p| paragraph(p.level, Some(size), &p.runs))
            .collect();
        let own = (!table.is_empty()).then_some(of_points);
        shapes += &placeholder(3, "Content", "", Some(1), own, &text);
    }
    if !table.is_empty() {
        shapes += &TABLE_SIZES
            .into_iter()
            .find_map(|size| of_table.holding(&table, size))
            .ok_or_else(split)?;
    }
    Ok((
        layout,
        format!(
            r#"<p:sld {}><p:cSld>{}</p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#,
            spaces(),
            tree(&shapes)
        ),
    ))
}

type Runs = Vec<(String, Look)>;

fn plain(runs: &Runs) -> String {
    runs.iter().map(|(words, _)| words.as_str()).collect()
}

struct Point {
    level: usize,
    runs: Runs,
}

impl Point {
    /// Two spaces before a point set it one step in.
    fn of(value: &Value) -> Result<Point, String> {
        let text = value.as_str().ok_or("each of `points` must be a string")?;
        let spaces: usize = (text.chars())
            .take_while(|c| c.is_whitespace())
            .map(|c| if c == '\t' { 2 } else { 1 })
            .sum();
        let text = text.trim();
        // A mark of its own would stand beside the slide's.
        let text = ["- ", "* ", "• "]
            .iter()
            .find_map(|mark| text.strip_prefix(mark))
            .unwrap_or(text);
        Ok(Point {
            level: (spaces / 2).min(2),
            runs: inline(text),
        })
    }
}

/// The cells of the table, each row as long as the longest.
fn rows(table: &[Value]) -> Result<Vec<Vec<Runs>>, String> {
    let mut rows = Vec::new();
    for row in table {
        let row = row
            .as_array()
            .ok_or("`table` must be a list of lists of cells")?;
        let row = row.iter().map(|cell| match cell {
            Value::Null => Ok(Runs::new()),
            Value::String(s) => Ok(inline(s)),
            Value::Number(_) | Value::Bool(_) => Ok(vec![(cell.to_string(), Look::default())]),
            _ => Err("a cell is text or a number".to_owned()),
        });
        rows.push(row.collect::<Result<Vec<Runs>, String>>()?);
    }
    let most = rows.iter().map(Vec::len).max().unwrap_or(0);
    if most == 0 {
        return Ok(Vec::new());
    }
    for row in &mut rows {
        row.resize(most, Runs::new());
    }
    Ok(rows)
}

/// How many letters `text` takes the room of: one of Chinese, Japanese or Korean, or a picture, is
/// twice as wide as one of Arial.
fn letters(text: &str) -> usize {
    text.chars()
        .map(|c| {
            if c >= '\u{1100}' && !matches!(c, '\u{1e00}'..='\u{2e7f}') {
                2
            } else {
                1
            }
        })
        .sum()
}

/// How many lines so many letters of `size` points take in `width`. A letter of Arial is about
/// half as wide as it is high; a little more, so that what is said to fit does.
fn lines(letters: usize, size: usize, width: usize) -> usize {
    let in_line = (width / POINT * 100 / (size * 54)).max(1);
    letters.div_ceil(in_line).max(1)
}

/// How high the points are in `size`, each under a space of its own.
fn height(points: &[Point], size: usize) -> usize {
    (points.iter())
        .map(|p| {
            let size = of_level(size, p.level);
            let width = WIDTH - (p.level + 1) * 22 * POINT;
            (lines(letters(&plain(&p.runs)), size, width) * size * 120 / 100 + 8) * POINT
        })
        .sum()
}

/// A point that is set in is a little smaller.
fn of_level(size: usize, level: usize) -> usize {
    (size - 2 * level).max(12)
}

fn paragraph(level: usize, size: Option<usize>, runs: &Runs) -> String {
    let set = match level {
        0 => String::new(),
        level => format!(r#" lvl="{level}""#),
    };
    set_paragraph(&set, level, size, runs)
}

/// `set`: attributes of the paragraph.
fn set_paragraph(set: &str, level: usize, size: Option<usize>, runs: &Runs) -> String {
    let size = size.map_or(String::new(), |size| {
        format!(r#" sz="{}""#, of_level(size, level) * 100)
    });
    // From the right, unless it is set to a side already.
    let right = match runs.iter().find_map(|(words, _)| super::from_right(words)) {
        Some(true) if set.contains("algn") => r#" rtl="1""#,
        Some(true) => r#" algn="r" rtl="1""#,
        _ => "",
    };
    let mut out = format!("<a:p><a:pPr{set}{right}/>");
    for (words, look) in runs {
        let mut set = size.clone();
        for (on, mark) in [
            (look.bold, r#" b="1""#),
            (look.italic, r#" i="1""#),
            (look.struck, r#" strike="sngStrike""#),
        ] {
            if on {
                set.push_str(mark);
            }
        }
        let font = match look.code {
            true => r#"<a:latin typeface="Courier New"/>"#,
            false => "",
        };
        let _ = write!(
            out,
            r#"<a:r><a:rPr{set}>{font}</a:rPr><a:t>{}</a:t></a:r>"#,
            escaped(words)
        );
    }
    out.push_str("</a:p>");
    out
}

/// A box whose place and look are the layout's, unless `own` says where it is.
fn placeholder(
    id: usize,
    name: &str,
    kind: &str,
    index: Option<usize>,
    own: Option<Frame>,
    text: &str,
) -> String {
    let kind = match kind {
        "" => String::new(),
        kind => format!(r#" type="{kind}""#),
    };
    let index = index.map_or(String::new(), |i| format!(r#" idx="{i}""#));
    let place = own.map_or(String::new(), |frame| frame.xml("a:xfrm"));
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph{kind}{index}/></p:nvPr></p:nvSpPr><p:spPr>{place}</p:spPr><p:txBody><a:bodyPr/><a:lstStyle/>{text}</p:txBody></p:sp>"#
    )
}

/// Whether the cells of column `c` under the head are amounts, which stand to the right.
fn amounts(rows: &[Vec<Runs>], c: usize) -> bool {
    let mut some = false;
    rows.iter().skip(1).all(|row| {
        let cell = plain(&row[c]);
        let digits = cell.contains(|c: char| c.is_ascii_digit());
        some |= digits;
        cell.trim().is_empty()
            || (digits && !cell.contains(['/', ':']) && !cell.contains(char::is_alphabetic))
    }) && some
}

impl Frame {
    /// The table in letters of `size` points, when it is no higher than the frame.
    fn holding(self, rows: &[Vec<Runs>], size: usize) -> Option<String> {
        let longest: Vec<usize> = (0..rows[0].len())
            .map(|c| {
                let of = rows.iter().map(|row| letters(&plain(&row[c])));
                of.max().unwrap_or(0).clamp(4, 40)
            })
            .collect();
        let all: usize = longest.iter().sum();
        let widths: Vec<usize> = longest.iter().map(|l| WIDTH * l / all).collect();
        if widths.iter().any(|w| *w < 3 * CELL.0) {
            return None;
        }
        let to_right: Vec<bool> = (0..widths.len()).map(|c| amounts(rows, c)).collect();
        let mut body = String::new();
        let mut high = 0;
        for (r, row) in rows.iter().enumerate() {
            let tallest = (row.iter().zip(&widths))
                .map(|(cell, width)| lines(letters(&plain(cell)), size, width - 2 * CELL.0))
                .max()
                .unwrap_or(1);
            let h = tallest * size * POINT * 120 / 100 + 2 * CELL.1;
            high += h;
            let _ = write!(body, r#"<a:tr h="{h}">"#);
            for (cell, to_right) in row.iter().zip(&to_right) {
                let side = if *to_right { r#" algn="r""# } else { "" };
                let mut cell = cell.clone();
                if r == 0 {
                    cell.iter_mut().for_each(|(_, look)| look.bold = true);
                }
                let line = |side: &str, width: usize| match width {
                    0 => format!(r#"<a:{side} w="0"><a:noFill/></a:{side}>"#),
                    width => format!(
                        r#"<a:{side} w="{width}"><a:solidFill><a:srgbClr val="BFBFBF"/></a:solidFill></a:{side}>"#
                    ),
                };
                let fill = match r {
                    0 => r#"<a:solidFill><a:srgbClr val="F2F2F2"/></a:solidFill>"#,
                    _ => "<a:noFill/>",
                };
                let _ = write!(
                    body,
                    r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>{}</a:txBody><a:tcPr marL="{2}" marR="{2}" marT="{3}" marB="{3}" anchor="ctr">{4}{5}{6}{7}{1}</a:tcPr></a:tc>"#,
                    set_paragraph(side, 0, Some(size), &cell),
                    fill,
                    CELL.0,
                    CELL.1,
                    line("lnL", 0),
                    line("lnR", 0),
                    line("lnT", 9_525),
                    line("lnB", 9_525),
                );
            }
            body.push_str("</a:tr>");
        }
        if high > self.h {
            return None;
        }
        let grid: String = widths
            .iter()
            .map(|w| format!(r#"<a:gridCol w="{w}"/>"#))
            .collect();
        let place = Frame { h: high, ..self }.xml("p:xfrm");
        Some(format!(
            r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="4" name="Table"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr>{place}<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr firstRow="1"/><a:tblGrid>{grid}</a:tblGrid>{body}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#
        ))
    }
}

fn tree(shapes: &str) -> String {
    format!(
        r#"<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>{shapes}</p:spTree>"#
    )
}

/// A box of the master or a layout: where it is and how its words stand in it.
fn model(id: usize, name: &str, kind: &str, frame: Frame, anchor: &str, style: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph{kind}/></p:nvPr></p:nvSpPr><p:spPr>{}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0" anchor="{anchor}"><a:normAutofit/></a:bodyPr><a:lstStyle>{style}</a:lstStyle><a:p><a:r><a:rPr/><a:t>{name}</a:t></a:r></a:p></p:txBody></p:sp>"#,
        frame.xml("a:xfrm")
    )
}

fn of_layout(layout: Layout) -> String {
    let (kind, name, boxes) = match layout {
        Layout::Opening => (
            "title",
            "Title Slide",
            model(
                2,
                "Title",
                r#" type="ctrTitle""#,
                Frame {
                    y: 130 * POINT,
                    h: 150 * POINT,
                },
                "b",
                r#"<a:lvl1pPr><a:defRPr sz="4000" b="1"/></a:lvl1pPr>"#,
            ) + &model(
                3,
                "Subtitle",
                r#" type="subTitle" idx="1""#,
                Frame {
                    y: 296 * POINT,
                    h: 100 * POINT,
                },
                "t",
                r#"<a:lvl1pPr marL="0" indent="0"><a:buNone/><a:defRPr sz="2200"><a:solidFill><a:srgbClr val="595959"/></a:solidFill></a:defRPr></a:lvl1pPr>"#,
            ),
        ),
        Layout::Points => (
            "obj",
            "Title and Content",
            model(2, "Title", r#" type="title""#, TITLE, "b", "")
                + &model(3, "Content", r#" idx="1""#, BODY, "t", ""),
        ),
        Layout::Title => (
            "titleOnly",
            "Title Only",
            model(2, "Title", r#" type="title""#, TITLE, "b", ""),
        ),
    };
    format!(
        r#"<p:sldLayout {} type="{kind}" preserve="1"><p:cSld name="{name}">{}</p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#,
        spaces(),
        tree(&boxes)
    )
}

fn master() -> String {
    let boxes = model(2, "Title", r#" type="title""#, TITLE, "b", "")
        + &model(3, "Content", r#" type="body" idx="1""#, BODY, "t", "");
    let letters = |size: usize, bold: &str| {
        format!(
            r#"<a:defRPr sz="{}"{bold} kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/><a:cs typeface="+mn-cs"/></a:defRPr>"#,
            size * 100
        )
    };
    let step = 22 * POINT;
    let points: String = (0..9)
        .map(|level| {
            let mark = ["•", "–", "▪"][level % 3];
            format!(
                r#"<a:lvl{0}pPr marL="{1}" indent="-{step}" algn="l"><a:lnSpc><a:spcPct val="100000"/></a:lnSpc><a:spcBef><a:spcPts val="800"/></a:spcBef><a:buFont typeface="{FONT}"/><a:buChar char="{mark}"/>{2}</a:lvl{0}pPr>"#,
                level + 1,
                (level + 1) * step,
                letters(of_level(SIZES[1], level), "")
            )
        })
        .collect();
    let other: String = (1..=9)
        .map(|level| {
            format!(
                r#"<a:lvl{level}pPr marL="0" algn="l">{}</a:lvl{level}pPr>"#,
                letters(18, "")
            )
        })
        .collect();
    let layouts: String = (1..=3)
        .map(|i| {
            format!(
                r#"<p:sldLayoutId id="{}" r:id="rId{i}"/>"#,
                2_147_483_648_u64 + i
            )
        })
        .collect();
    format!(
        r#"<p:sldMaster {}><p:cSld><p:bg><p:bgPr><a:solidFill><a:schemeClr val="bg1"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>{}</p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst>{layouts}</p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr algn="l"><a:lnSpc><a:spcPct val="95000"/></a:lnSpc><a:buNone/>{}</a:lvl1pPr></p:titleStyle><p:bodyStyle>{points}</p:bodyStyle><p:otherStyle>{other}</p:otherStyle></p:txStyles></p:sldMaster>"#,
        spaces(),
        tree(&boxes),
        letters(30, r#" b="1""#)
    )
}

fn theme() -> String {
    let colour =
        |name: &str, hex: &str| format!(r#"<a:{name}><a:srgbClr val="{hex}"/></a:{name}>"#);
    let colours: String = [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "404040"),
        ("lt2", "F2F2F2"),
        ("accent1", "2F6FDE"),
        ("accent2", "D9722E"),
        ("accent3", "3E9B5F"),
        ("accent4", "8A63C9"),
        ("accent5", "C94F6D"),
        ("accent6", "B58A1B"),
        ("hlink", "0563C1"),
        ("folHlink", "954F72"),
    ]
    .iter()
    .map(|(name, hex)| colour(name, hex))
    .collect();
    let font = |name: &str| {
        format!(
            r#"<a:{name}><a:latin typeface="{FONT}"/><a:ea typeface=""/><a:cs typeface=""/></a:{name}>"#
        )
    };
    // PowerPoint wants three of each, whether or not anything uses them.
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let line = format!(r#"<a:ln w="9525">{fill}<a:prstDash val="solid"/></a:ln>"#);
    let effect = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    format!(
        r#"<a:theme xmlns:a="{DRAWING}" name="Plain"><a:themeElements><a:clrScheme name="Plain">{colours}</a:clrScheme><a:fontScheme name="Plain">{}{}</a:fontScheme><a:fmtScheme name="Plain"><a:fillStyleLst>{}</a:fillStyleLst><a:lnStyleLst>{}</a:lnStyleLst><a:effectStyleLst>{}</a:effectStyleLst><a:bgFillStyleLst>{}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#,
        font("majorFont"),
        font("minorFont"),
        fill.repeat(3),
        line.repeat(3),
        effect.repeat(3),
        fill.repeat(3)
    )
}
