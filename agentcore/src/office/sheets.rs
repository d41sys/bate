//! An Excel workbook from rows of cells.

use super::{FONT, Made, Package, RELATIONS, escaped, numbered};
use serde_json::Value;
use std::fmt::Write as _;

const SPACE: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";
const MAX_SHEETS: usize = 50;
const MAX_CELLS: usize = 200_000;
const MAX_COLUMNS: usize = 1_000;
/// What a cell holds at most in Excel, and a formula.
const MAX_TEXT: usize = 32_767;
const MAX_FORMULA: usize = 8_192;
/// The first whole number with more digits than Excel keeps.
const LONGEST: f64 = 1e15;
/// The widest a column is made for its words; longer ones are broken into lines.
const WIDEST: usize = 60;

/// The functions a formula may use, each with one answer and none that reaches out of the file.
/// One that is not here is refused: Excel would show `#NAME?`, or ask the web.
const KNOWN: &str = "ABS ACCRINT ACCRINTM ACOS ACOSH ADDRESS AND AREAS ASIN ASINH ATAN ATAN2 ATANH AVEDEV \
    AVERAGE AVERAGEA AVERAGEIF AVERAGEIFS BIN2DEC BIN2HEX BIN2OCT BINOMDIST CEILING CHAR \
    CHIDIST CHIINV CHITEST CHOOSE CLEAN CODE COLUMN COLUMNS COMBIN CONCATENATE CONFIDENCE \
    CONVERT CORREL COS COSH COUNT COUNTA COUNTBLANK COUNTIF COUNTIFS COVAR CRITBINOM CUMIPMT \
    CUMPRINC DATE DATEDIF DATEVALUE DAVERAGE DAY DAYS360 DB DCOUNT DCOUNTA DDB DEC2BIN \
    DEC2HEX DEC2OCT DEGREES DELTA DEVSQ DGET DISC DMAX DMIN DOLLAR DOLLARDE DOLLARFR \
    DPRODUCT DSTDEV DSTDEVP DSUM DURATION DVAR DVARP EDATE EFFECT EOMONTH ERF ERFC \
    ERROR.TYPE EVEN EXACT EXP EXPONDIST FACT FACTDOUBLE FALSE FDIST FIND FINV FISHER \
    FISHERINV FIXED FLOOR FORECAST FTEST FV FVSCHEDULE GAMMADIST GAMMAINV GAMMALN GCD \
    GEOMEAN GESTEP HARMEAN HEX2BIN HEX2DEC HEX2OCT HLOOKUP HOUR HYPGEOMDIST IF IFERROR INDEX \
    INT INTERCEPT INTRATE IPMT IRR ISBLANK ISERR ISERROR ISEVEN ISLOGICAL ISNA \
    ISNONTEXT ISNUMBER ISODD ISPMT ISREF ISTEXT KURT LARGE LCM LEFT LEN LN LOG LOG10 LOGINV \
    LOGNORMDIST LOOKUP LOWER MATCH MAX MAXA MDETERM MDURATION MEDIAN MID MIN MINA MINUTE \
    MIRR MOD MODE MONTH MROUND MULTINOMIAL N NA NEGBINOMDIST NETWORKDAYS NETWORKDAYS.INTL NOMINAL NORMDIST \
    NORMINV NORMSDIST NORMSINV NOT NOW NPER NPV OCT2BIN OCT2DEC OCT2HEX ODD OFFSET OR \
    PEARSON PERCENTILE PERCENTRANK PERMUT PI PMT POISSON POWER PPMT PRICE PRICEDISC PRICEMAT \
    PROB PRODUCT PROPER PV QUARTILE QUOTIENT RADIANS RAND RANDBETWEEN RANK RATE RECEIVED \
    REPLACE REPT RIGHT ROMAN ROUND ROUNDDOWN ROUNDUP ROW ROWS RSQ SEARCH SECOND SERIESSUM \
    SIGN SIN SINH SKEW SLN SLOPE SMALL SQRT SQRTPI STANDARDIZE STDEV STDEVA STDEVP STDEVPA \
    STEYX SUBSTITUTE SUBTOTAL SUM SUMIF SUMIFS SUMPRODUCT SUMSQ SUMX2MY2 SUMX2PY2 SUMXMY2 \
    SYD T TAN TANH TBILLEQ TBILLPRICE TBILLYIELD TDIST TEXT TIME TIMEVALUE TINV TODAY TRIM \
    TRIMMEAN TRUE TRUNC TTEST TYPE UPPER VALUE VAR VARA VARP VARPA VDB VLOOKUP WEEKDAY \
    WEEKNUM WEIBULL WORKDAY WORKDAY.INTL XIRR XNPV YEAR YEARFRAC YIELD YIELDDISC YIELDMAT ZTEST";
/// Those that came after Excel 2007: a file names them with `NEWER` before the name, or the cell
/// shows `#NAME?`.
const KNOWN_NEWER: &str = "ACOT ACOTH AGGREGATE ARABIC BASE BETA.DIST BETA.INV BINOM.DIST BINOM.DIST.RANGE \
    BINOM.INV BITAND BITLSHIFT BITOR BITRSHIFT BITXOR CEILING.MATH CHISQ.DIST CHISQ.DIST.RT \
    CHISQ.INV CHISQ.INV.RT CHISQ.TEST COMBINA CONCAT CONFIDENCE.NORM CONFIDENCE.T COT COTH \
    COVARIANCE.P COVARIANCE.S CSC CSCH DAYS DECIMAL EXPON.DIST F.DIST F.DIST.RT F.INV \
    F.INV.RT F.TEST FLOOR.MATH FORECAST.LINEAR FORMULATEXT GAMMA GAMMA.DIST GAMMA.INV \
    GAMMALN.PRECISE GAUSS HYPGEOM.DIST IFNA IFS ISFORMULA ISOWEEKNUM LOGNORM.DIST \
    LOGNORM.INV MAXIFS MINIFS MODE.SNGL NEGBINOM.DIST NORM.DIST NORM.INV NORM.S.DIST \
    NORM.S.INV NUMBERVALUE PDURATION PERCENTILE.EXC PERCENTILE.INC PERCENTRANK.EXC \
    PERCENTRANK.INC PERMUTATIONA PHI POISSON.DIST QUARTILE.EXC QUARTILE.INC RANK.AVG RANK.EQ \
    RRI SEC SECH SHEET SHEETS SKEW.P STDEV.P STDEV.S SWITCH T.DIST T.DIST.2T T.DIST.RT T.INV \
    T.INV.2T T.TEST TEXTAFTER TEXTBEFORE TEXTJOIN UNICHAR UNICODE VALUETOTEXT VAR.P VAR.S \
    WEIBULL.DIST XLOOKUP XMATCH XOR Z.TEST";
const NEWER: &str = "_xlfn.";
/// What a file puts before some of the newest, after `NEWER`.
const NEWEST: &str = "_xlws.";
/// Functions whose answer fills cells beside theirs: a file says so in a way this one does not.
const SPREADING: [&str; 18] = [
    "CHOOSECOLS",
    "CHOOSEROWS",
    "DROP",
    "EXPAND",
    "FILTER",
    "HSTACK",
    "RANDARRAY",
    "SEQUENCE",
    "SORT",
    "SORTBY",
    "TAKE",
    "TEXTSPLIT",
    "TOCOL",
    "TOROW",
    "UNIQUE",
    "VSTACK",
    "WRAPCOLS",
    "WRAPROWS",
];
/// A way a cell is shown: its number format, and whether it is of the head row or broken into
/// lines. Its place in the list is the number a cell names it by.
#[derive(Clone, PartialEq, Eq, Default)]
struct Style {
    format: String,
    head: bool,
    wrapped: bool,
}

enum Cell {
    Empty,
    Text(String),
    Number(f64, &'static str),
    Truth(bool),
    /// Whether it works on whole ranges at once, as `{=…}` does in Excel.
    Formula(String, bool),
}

pub fn make(title: Option<&str>, sheets: &Value) -> Result<Made, String> {
    let sheets = sheets.as_array().filter(|s| !s.is_empty());
    let sheets = sheets.ok_or("`sheets` must be a list of at least one sheet")?;
    if sheets.len() > MAX_SHEETS {
        return Err(format!(
            "a workbook made here has at most {MAX_SHEETS} sheets"
        ));
    }
    let names = names(sheets)?;
    let mut styles = vec![Style::default()];
    let mut package = Package::new("xl/workbook.xml", title);
    let (mut listed, mut parts, mut words, mut cells) =
        (String::new(), Vec::new(), String::new(), 0);
    for (i, (sheet, name)) in sheets.iter().zip(&names).enumerate() {
        let id = i + 1;
        let _ = write!(
            listed,
            r#"<sheet name="{}" sheetId="{id}" r:id="rId{id}"/>"#,
            spelled(name)
        );
        let _ = writeln!(words, "[sheet: {name}]");
        let xml = of_sheet(sheet, name, &names, &mut styles, &mut words, &mut cells)?;
        parts.push((format!("worksheets/sheet{id}.xml"), xml));
    }
    package.part(
        "xl/workbook.xml",
        &format!("{TYPE}.sheet.main+xml"),
        // No sum has its result in the file: the program that opens it works them out. Without a
        // view of the book, which each sheet names, Excel may end when it is to print.
        format!(
            r#"<workbook xmlns="{SPACE}" xmlns:r="{RELATIONS}"><bookViews><workbookView/></bookViews><sheets>{listed}</sheets><calcPr calcId="0" fullCalcOnLoad="1"/></workbook>"#
        ),
    );
    let mut to: Vec<(&str, String)> = (parts.iter())
        .map(|(name, _)| ("worksheet", name.clone()))
        .collect();
    to.push(("styles", "styles.xml".to_owned()));
    package.relations("xl/workbook.xml", &to);
    for (name, xml) in parts {
        package.part(&format!("xl/{name}"), &format!("{TYPE}.worksheet+xml"), xml);
    }
    package.part(
        "xl/styles.xml",
        &format!("{TYPE}.styles+xml"),
        look(&styles),
    );
    Ok(Made {
        holds: match sheets.len() {
            1 => "1 sheet".to_owned(),
            n => format!("{n} sheets"),
        },
        bytes: package.zipped()?,
        words,
    })
}

fn names(sheets: &[Value]) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = Vec::new();
    for (i, sheet) in sheets.iter().enumerate() {
        let name = match &sheet["name"] {
            Value::Null => format!("Sheet{}", i + 1),
            Value::String(name) => name.trim().to_owned(),
            _ => return Err(format!("the name of sheet {} must be a string", i + 1)),
        };
        let wrong = name.is_empty()
            || name.encode_utf16().count() > 31
            || name.contains(['[', ']', ':', '*', '?', '/', '\\'])
            || name.contains(char::is_control)
            || name.starts_with('\'')
            || name.ends_with('\'')
            || name.eq_ignore_ascii_case("history");
        if wrong {
            return Err(format!(
                "{name:?} cannot be the name of a sheet: 1 to 31 letters, without [ ] : * ? / \\ or ' at an end"
            ));
        }
        if names
            .iter()
            .any(|n| n.to_lowercase() == name.to_lowercase())
        {
            return Err(format!("two sheets are named {name}"));
        }
        names.push(name);
    }
    Ok(names)
}

fn of_sheet(
    sheet: &Value,
    name: &str,
    names: &[String],
    styles: &mut Vec<Style>,
    words: &mut String,
    cells: &mut usize,
) -> Result<String, String> {
    let rows = sheet["rows"]
        .as_array()
        .ok_or_else(|| format!("sheet {name} has no `rows`: a list of lists of cells"))?;
    let formats: Vec<&str> = match &sheet["formats"] {
        Value::Null => Vec::new(),
        Value::Array(list) => list
            .iter()
            .map(|f| f.as_str().filter(|f| *f != "General").unwrap_or_default())
            .collect(),
        _ => return Err(format!("`formats` of sheet {name} must be a list")),
    };
    if let Some(wrong) = formats.iter().find(|f| !format_ok(f)) {
        return Err(format!(
            "{wrong:?} is not a number format of Excel: write one such as #,##0.00, 0.0% or yyyy-mm-dd, with words in quotes, as in #,##0 \"đ\""
        ));
    }
    let (mut data, mut widths) = (String::new(), Vec::<usize>::new());
    for (r, row) in rows.iter().enumerate() {
        let row = row
            .as_array()
            .ok_or_else(|| format!("row {} of sheet {name} must be a list of cells", r + 1))?;
        *cells += row.len();
        if *cells > MAX_CELLS || row.len() > MAX_COLUMNS {
            return Err(format!(
                "too much for one file: at most {MAX_CELLS} cells, and {MAX_COLUMNS} in a row"
            ));
        }
        let head = r == 0 && rows.len() > 1;
        let _ = write!(data, r#"<row r="{}">"#, r + 1);
        for (c, value) in row.iter().enumerate() {
            let place = format!("{}{}", letters(c), r + 1);
            let wrong = |why: String| format!("{place} of sheet {name}: {why}");
            let cell = cell(value, names).map_err(wrong)?;
            if c > 0 {
                words.push('\t');
            }
            words.push_str(&match value {
                Value::Null => String::new(),
                Value::String(s) => s.replace(['\n', '\t'], " "),
                other => other.to_string(),
            });
            let shown = match value {
                Value::String(s) => s.lines().map(|l| l.chars().count()).max().unwrap_or(0),
                Value::Null => 0,
                other => other.to_string().len(),
            };
            let shown = match &cell {
                // How long its result is, nobody knows; a sum is longer than what it adds.
                Cell::Formula(..) => 12,
                // Room for the signs of the format.
                Cell::Number(..) => shown + 3,
                _ => shown,
            };
            if widths.len() <= c {
                widths.resize(c + 1, 0);
            }
            widths[c] = widths[c].max(shown);
            let own = match &cell {
                Cell::Number(_, own) => own,
                _ => "",
            };
            let given = formats.get(c).copied().filter(|f| !f.is_empty());
            let style = Style {
                format: match (&cell, head) {
                    (Cell::Number(..) | Cell::Formula(..), false) => given.unwrap_or(own),
                    _ => own,
                }
                .to_owned(),
                head,
                wrapped: matches!(&cell, Cell::Text(s) if shown > WIDEST || s.contains('\n')),
            };
            let style = match styles.iter().position(|s| *s == style) {
                Some(at) => at,
                None => {
                    styles.push(style);
                    styles.len() - 1
                }
            };
            write_cell(&mut data, &place, style, &cell);
        }
        data.push_str("</row>");
        words.push('\n');
    }
    let mut columns = String::new();
    for (c, width) in widths.iter().enumerate() {
        let _ = write!(
            columns,
            r#"<col min="{0}" max="{0}" width="{1}" customWidth="1"/>"#,
            c + 1,
            (width + 3).clamp(9, WIDEST + 3)
        );
    }
    if !columns.is_empty() {
        columns = format!("<cols>{columns}</cols>");
    }
    // The head row stays while the others are scrolled.
    let view = match rows.len() > 1 {
        true => {
            r#"<sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView>"#
        }
        false => r#"<sheetView workbookViewId="0"/>"#,
    };
    Ok(format!(
        r#"<worksheet xmlns="{SPACE}"><sheetViews>{view}</sheetViews><sheetFormatPr defaultRowHeight="15"/>{columns}<sheetData>{data}</sheetData></worksheet>"#
    ))
}

/// A column's letters: 0 is A, 26 is AA.
fn letters(mut column: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.insert(0, b'A' + (column % 26) as u8);
        match (column / 26).checked_sub(1) {
            Some(next) => column = next,
            None => return String::from_utf8_lossy(&out).into_owned(),
        }
    }
}

/// `escaped` for a workbook, where `_x0041_` stays what it is and is not read as `A`.
fn spelled(text: &str) -> String {
    let text = escaped(text);
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for at in numbered(&text) {
        out.push_str(&text[from..at]);
        out.push_str("_x005F_");
        from = at + 1;
    }
    out.push_str(&text[from..]);
    out
}

fn write_cell(out: &mut String, place: &str, style: usize, cell: &Cell) {
    let _ = match cell {
        Cell::Empty => return,
        Cell::Text(text) => write!(
            out,
            r#"<c r="{place}" s="{style}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
            spelled(text)
        ),
        Cell::Number(n, _) => write!(out, r#"<c r="{place}" s="{style}"><v>{n}</v></c>"#),
        Cell::Truth(on) => write!(
            out,
            r#"<c r="{place}" s="{style}" t="b"><v>{}</v></c>"#,
            u8::from(*on)
        ),
        Cell::Formula(formula, whole) => {
            let kind = match whole {
                true => format!(r#" t="array" ref="{place}""#),
                false => String::new(),
            };
            write!(
                out,
                r#"<c r="{place}" s="{style}"><f{kind}>{}</f></c>"#,
                spelled(formula)
            )
        }
    };
}

fn cell(value: &Value, sheets: &[String]) -> Result<Cell, String> {
    Ok(match value {
        Value::Null => Cell::Empty,
        Value::Bool(on) => Cell::Truth(*on),
        Value::Number(n) => {
            let size = n.as_f64().ok_or("not a number Excel can hold")?;
            if n.is_f64() && size.abs() >= LONGEST {
                return Err("a number this long loses its last digits: give it as text".into());
            }
            match size.abs() {
                // An order or an account: Excel would change its last digits.
                long if long >= LONGEST => Cell::Text(n.to_string()),
                long if long >= 1e11 && !n.is_f64() => Cell::Number(size, "0"),
                _ => Cell::Number(size, ""),
            }
        }
        Value::String(text) => {
            let text = text.replace("\r\n", "\n");
            if text.chars().count() > MAX_TEXT {
                return Err(format!("more than {MAX_TEXT} letters"));
            }
            if let Some(formula) = text.strip_prefix('=') {
                let formula = formula_of(formula.trim(), sheets)?;
                let whole = works_on_ranges(&formula);
                return Ok(Cell::Formula(formula, whole));
            }
            // As in Excel: what comes after it is text, whatever it looks like.
            if let Some(text) = text.strip_prefix('\'') {
                return Ok(Cell::Text(text.to_owned()));
            }
            match number(&text) {
                Some((n, format)) => Cell::Number(n, format),
                None if text.is_empty() => Cell::Empty,
                None => Cell::Text(text),
            }
        }
        _ => return Err("a cell is text, a number, true, false or null".into()),
    })
}

/// Text that is a number, a part of a hundred or a date, as one and the format that shows it so:
/// a sum would leave out the text. A number with a zero in front (a telephone number, a code) is
/// text, and so is one longer than Excel keeps whole.
fn number(text: &str) -> Option<(f64, &'static str)> {
    if let Some(date) = date(text) {
        return Some(date);
    }
    let (body, parts) = match text.strip_suffix('%') {
        Some(body) => (body, true),
        None => (text, false),
    };
    let digits = body.strip_prefix('-').unwrap_or(body);
    let (whole, rest) = match digits.split_once('.') {
        Some((whole, rest)) => (whole, Some(rest)),
        None => (digits, None),
    };
    let only = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let grouped = whole.contains(',');
    let whole = match grouped {
        true => {
            let mut groups = whole.split(',');
            let first = groups.next()?;
            if !only(first) || first.len() > 3 || !groups.all(|g| only(g) && g.len() == 3) {
                return None;
            }
            whole.replace(',', "")
        }
        false => whole.to_owned(),
    };
    let ok = only(&whole)
        && (whole == "0" || !whole.starts_with('0'))
        && rest.is_none_or(only)
        && whole.len() + rest.map_or(0, str::len) <= 15;
    if !ok {
        return None;
    }
    let sign = if body.starts_with('-') { "-" } else { "" };
    let n: f64 = format!("{sign}{whole}.{}", rest.unwrap_or("0"))
        .parse()
        .ok()?;
    Some(match (parts, grouped, rest.is_some()) {
        // Divided as it is written, so that 12.5% is 0.125 and not a little off.
        (true, _, false) => (n / 100.0, "0%"),
        (true, _, true) => (n / 100.0, "0.0#%"),
        (_, true, false) => (n, "#,##0"),
        (_, true, true) => (n, "#,##0.00"),
        // Else it is shown as 1.23457E+11.
        _ if whole.len() > 11 && rest.is_none() => (n, "0"),
        _ => (n, ""),
    })
}

/// `2026-03-05`, alone or with `14:30`, as the day number of Excel.
fn date(text: &str) -> Option<(f64, &'static str)> {
    let (day, time) = match text.split_once([' ', 'T']) {
        Some((day, time)) => (day, Some(time)),
        None => (text, None),
    };
    let part = |s: &str, len: usize| -> Option<i64> {
        (s.len() == len && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?
    };
    let mut parts = day.split('-');
    let (y, m, d) = (
        part(parts.next()?, 4)?,
        part(parts.next()?, 2)?,
        part(parts.next()?, 2)?,
    );
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let longest = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    // Excel counts a day that never was, 1900-02-29: before it, its numbers are off by one.
    if parts.next().is_some() || !(1..=longest).contains(&d) || y < 1901 {
        return None;
    }
    let (sy, sm) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = sy / 400;
    let yoe = sy - era * 400;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + (153 * sm + 2) / 5 + d - 1;
    // Days from 1899-12-30.
    let serial = era * 146_097 + doe - 719_468 + 25_569;
    let Some(time) = time else {
        return Some((serial as f64, "yyyy-mm-dd"));
    };
    let mut parts = time.split(':');
    let (h, min) = (part(parts.next()?, 2)?, part(parts.next()?, 2)?);
    let sec = match parts.next() {
        Some(sec) => part(sec, 2)?,
        None => 0,
    };
    if parts.next().is_some() || h > 23 || min > 59 || sec > 59 {
        return None;
    }
    let seconds = h * 3600 + min * 60 + sec;
    Some((
        serial as f64 + seconds as f64 / 86_400.0,
        "yyyy-mm-dd hh:mm",
    ))
}

/// A formula without its `=`, as a file holds it. What Excel would take for a mistake makes it
/// offer to repair the file, and drop the formula.
fn formula_of(formula: &str, sheets: &[String]) -> Result<String, String> {
    if formula.is_empty() {
        return Err("the formula is empty".into());
    }
    if formula.len() > MAX_FORMULA {
        return Err("the formula is too long".into());
    }
    // The file leaves such a letter out, and what was read as two words would be one in it.
    if formula.chars().any(|c| !super::allowed(c)) {
        return Err("a letter in the formula cannot be in a file".into());
    }
    let mut out = String::new();
    let mut open: Vec<char> = Vec::new();
    let mut chars = formula.char_indices().peekable();
    // The word that is being read: the name of a function, a cell or a sheet.
    let mut word = String::new();
    let mut last = ' ';
    while let Some((at, c)) = chars.next() {
        if c.is_whitespace() && !word.is_empty() && formula[at..].trim_start().starts_with('(') {
            continue;
        }
        let joins = matches!(c, '*' | '/' | '^' | '&');
        if joins
            && matches!(
                last,
                ' ' | '+' | '-' | '*' | '/' | '^' | '&' | '=' | '<' | '>' | '(' | ','
            )
        {
            return Err(format!("`{c}` has nothing before it"));
        }
        let compares = matches!(c, '=' | '<' | '>');
        // `<>`, `<=` and `>=` are one sign, with nothing between its two letters.
        let second = match c {
            '>' => out.ends_with('<'),
            '=' => out.ends_with('<') || (out.ends_with('>') && !out.ends_with("<>")),
            _ => false,
        };
        if compares
            && !second
            && matches!(
                last,
                ' ' | '+' | '-' | '*' | '/' | '^' | '&' | '=' | '<' | '>' | '(' | ','
            )
        {
            return Err(format!("`{c}` has nothing before it"));
        }
        if (last == '"' && (c.is_alphanumeric() || matches!(c, '(' | '"' | '\'')))
            || (c == '"' && (last.is_alphanumeric() || last == '"'))
        {
            return Err("a sign such as & is missing beside a text".into());
        }
        if last == ')' && (c.is_alphanumeric() || matches!(c, '(' | '"' | '\'' | '$')) {
            return Err("a sign is missing after a closed parenthesis".into());
        }
        match c {
            '"' | '\'' => {
                let mut inside = String::new();
                loop {
                    match chars.next() {
                        Some((_, n)) if n == c => {
                            if chars.peek().is_some_and(|(_, n)| *n == c) {
                                chars.next();
                                inside.push(c);
                            } else {
                                break;
                            }
                        }
                        Some((_, n)) => inside.push(n),
                        None => return Err("a quote is not closed".into()),
                    }
                }
                out.push_str(&word);
                word.clear();
                if c == '"' && inside.encode_utf16().count() > 255 {
                    return Err("a text in a formula has at most 255 letters".into());
                }
                let twice = inside.replace(c, &format!("{c}{c}"));
                let _ = write!(out, "{c}{twice}{c}");
                if c == '\'' {
                    if chars.peek().is_none_or(|(_, n)| *n != '!') {
                        return Err("text in a formula stands in double quotes".into());
                    }
                    known(&inside, sheets)?;
                    once(&out[..out.len() - twice.len() - 2])?;
                }
            }
            '(' => {
                let begins = matches!(
                    last,
                    ' ' | '+' | '-' | '*' | '/' | '^' | '&' | '=' | '<' | '>' | '(' | ','
                );
                if word.is_empty() && !begins {
                    return Err(format!("`(` has no place after `{last}`"));
                }
                out.push_str(&function(&word)?);
                word.clear();
                out.push(c);
                open.push(')');
            }
            '{' => {
                out.push_str(&std::mem::take(&mut word));
                out.push(c);
                open.push('}');
            }
            ')' | '}' => {
                if matches!(last, '+' | '-' | '*' | '/' | '^' | '&' | '=' | '<' | '>') {
                    return Err(format!("`{last}` has nothing after it"));
                }
                if open.pop() != Some(c) {
                    return Err("a parenthesis is closed that is not open".into());
                }
                out.push_str(&std::mem::take(&mut word));
                out.push(c);
            }
            '[' | ']' => return Err("a formula cannot name another file or a table".into()),
            '|' | '@' | '#' => return Err(format!("`{c}` has no meaning in a formula here")),
            '“' | '”' | '‘' | '’' => return Err("write \" as the quote".into()),
            ';' if open.last() != Some(&'}') => {
                return Err("a comma stands between what a function is given, not `;`".into());
            }
            '!' if last != '\'' => {
                once(&out)?;
                known(&word, sheets)?;
                // In quotes always: `2025` or `Q1` is a number or a cell without.
                let _ = write!(out, "'{}'!", std::mem::take(&mut word));
            }
            c if c.is_alphanumeric() || matches!(c, '_' | '.') => word.push(c),
            // Of the spaces there are, Excel takes one.
            c if c.is_whitespace() => {
                out.push_str(&std::mem::take(&mut word));
                out.push(' ');
            }
            '+' | '-' | '*' | '/' | '^' | '&' | '=' | '<' | '>' | '%' | ',' | ';' | ':' | '$'
            | '!' => {
                out.push_str(&std::mem::take(&mut word));
                out.push(c);
            }
            // Only what is known is let through: a letter nobody thought of could end a name here
            // and not in Excel.
            c => return Err(format!("`{c}` has no meaning in a formula here")),
        }
        if !c.is_whitespace() {
            last = c;
        }
    }
    out.push_str(&word);
    if !open.is_empty() {
        return Err("a parenthesis is not closed".into());
    }
    if matches!(
        last,
        '+' | '-' | '*' | '/' | '^' | '&' | '=' | '<' | '>' | ',' | '!' | ':' | '$'
    ) {
        return Err(format!("the formula ends in `{last}`"));
    }
    if numbered(&out).next().is_some() {
        return Err("a letter in a formula is written as itself, not as `_x0041_`".into());
    }
    Ok(out)
}

/// A range names its sheet once, before its first cell.
fn once(before: &str) -> Result<(), String> {
    match before.trim_end().ends_with(':') {
        true => Err(
            "a range names one sheet, once, as in Sheet!A1:B2: add sheets up one by one, as in Jan!B2+Feb!B2"
                .into(),
        ),
        false => Ok(()),
    }
}

/// Whether a range stands where one value belongs, beside a sign as in
/// `SUM(IF(A2:A9="x",B2:B9))` or in a function as in `SUM(LEN(A2:A9))`: Excel works such a formula
/// out cell by cell only when the file says that it is one of ranges. To say so of one that needs
/// it not changes no answer.
fn works_on_ranges(formula: &str) -> bool {
    let sign = |c: char| matches!(c, '+' | '-' | '*' | '/' | '^' | '&' | '=' | '<' | '>');
    // Without the texts and the names of sheets.
    let mut plain = String::new();
    let mut quote = None;
    for c in formula.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None if c.is_whitespace() || c == '!' => {}
            None => plain.push(c),
        }
    }
    let of_cell = |c: char| c.is_ascii_alphanumeric() || c == '$';
    // The functions that are open, and how many values each was given before.
    let mut within: Vec<(&str, usize)> = Vec::new();
    for (at, c) in plain.char_indices() {
        let before = &plain[..at];
        match c {
            '(' => {
                let of_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_');
                let name = &before[before.trim_end_matches(of_name).len()..];
                within.push((name.strip_prefix(NEWER).unwrap_or(name), 0));
            }
            ')' => drop(within.pop()),
            ',' => {
                if let Some((_, given)) = within.last_mut() {
                    *given += 1;
                }
            }
            ':' => {
                let before = before.trim_end_matches(of_cell).chars().next_back();
                let after = (plain[at + 1..].trim_start_matches(of_cell).chars()).next();
                if before.is_some_and(sign)
                    || after.is_some_and(|c| sign(c) || c == '%')
                    || (within.last()).is_some_and(|(name, given)| !takes_ranges(name, *given))
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether the function takes a range as the value after `given` others.
fn takes_ranges(name: &str, given: usize) -> bool {
    const ALL: &str = "AGGREGATE AND AVERAGE AVERAGEA COLUMNS CONCAT CORREL COUNT COUNTA \
        COUNTBLANK DEVSQ FORECAST FORECAST.LINEAR GEOMEAN HARMEAN INTERCEPT IRR MAX MAXA MEDIAN \
        MIN MINA MIRR MODE MODE.SNGL NETWORKDAYS NETWORKDAYS.INTL NPV OFFSET OR PRODUCT ROWS \
        SLOPE STDEV STDEV.P STDEV.S STDEVP SUBTOTAL SUM SUMPRODUCT SUMSQ TEXTJOIN VAR VAR.P VAR.S \
        VARP WORKDAY WORKDAY.INTL XIRR XNPV";
    match name {
        "COUNTIF" | "COUNTIFS" => given.is_multiple_of(2),
        "SUMIF" | "AVERAGEIF" => given != 1,
        "SUMIFS" | "AVERAGEIFS" | "MAXIFS" | "MINIFS" => given == 0 || !given.is_multiple_of(2),
        "VLOOKUP" | "HLOOKUP" | "LOOKUP" | "MATCH" | "XLOOKUP" | "XMATCH" => given > 0,
        "RANK" | "RANK.EQ" | "RANK.AVG" => given == 1,
        "INDEX" | "LARGE" | "SMALL" | "PERCENTILE" | "PERCENTILE.INC" | "PERCENTILE.EXC"
        | "QUARTILE" | "QUARTILE.INC" | "QUARTILE.EXC" => given == 0,
        _ => ALL.split(' ').any(|known| known == name),
    }
}

/// The sheet a formula names is one of this file's.
fn known(name: &str, sheets: &[String]) -> Result<(), String> {
    if name.contains(['[', ']', '/', '\\']) {
        return Err("a formula cannot name another file".into());
    }
    let lower = name.to_lowercase();
    match sheets.iter().any(|s| s.to_lowercase() == lower) {
        true => Ok(()),
        false => Err(format!("there is no sheet named {name}")),
    }
}

/// The name before a parenthesis, as the file has it.
fn function(name: &str) -> Result<String, String> {
    if name.is_empty() {
        return Ok(String::new());
    }
    let upper = name.to_uppercase();
    // As Excel itself writes them in a file.
    let mut plain = upper.as_str();
    for before in [NEWER, NEWEST] {
        plain = (plain.strip_prefix(&before.to_uppercase())).unwrap_or(plain);
    }
    let of = |list: &str| list.split(' ').any(|known| known == plain);
    if of(KNOWN) {
        return Ok(plain.to_owned());
    }
    if of(KNOWN_NEWER) {
        return Ok(format!("{NEWER}{plain}"));
    }
    Err(match SPREADING.contains(&plain) {
        true => format!(
            "{plain} fills more than its own cell, which a file made here cannot say: write the rows out"
        ),
        false => format!("{plain} is not a function that a file made here may use"),
    })
}

/// Whether Excel takes `format`: it knows letters as parts of a date, or in quotes.
fn format_ok(format: &str) -> bool {
    let mut left = String::new();
    let mut chars = format.chars();
    let (mut quoted, mut bracket) = (false, false);
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '\\' | '_' | '*' => {
                if chars.next().is_none() {
                    return false;
                }
            }
            '[' if !bracket => bracket = true,
            ']' if bracket => bracket = false,
            '[' | ']' => return false,
            c if c.is_control() => return false,
            _ if bracket => {}
            c => left.push(c.to_ascii_lowercase()),
        }
    }
    let left = (left.replace("am/pm", "").replace("a/p", ""))
        .replace("e+", "")
        .replace("e-", "");
    !quoted
        && !bracket
        && format.len() <= 200
        && format.matches(';').count() <= 3
        && left
            .chars()
            .all(|c| !c.is_alphabetic() || "ymdhs".contains(c))
}

fn look(styles: &[Style]) -> String {
    let mut formats: Vec<&str> = Vec::new();
    for style in styles {
        if !style.format.is_empty() && !formats.contains(&style.format.as_str()) {
            formats.push(&style.format);
        }
    }
    // The numbers under it are Excel's own formats.
    const OWN: usize = 164;
    let mut out = format!(r#"<styleSheet xmlns="{SPACE}">"#);
    if !formats.is_empty() {
        let _ = write!(out, r#"<numFmts count="{}">"#, formats.len());
        for (i, format) in formats.iter().enumerate() {
            let _ = write!(
                out,
                r#"<numFmt numFmtId="{}" formatCode="{}"/>"#,
                OWN + i,
                spelled(format)
            );
        }
        out.push_str("</numFmts>");
    }
    let _ = write!(
        out,
        r#"<fonts count="2"><font><sz val="11"/><name val="{FONT}"/></font><font><b/><sz val="11"/><name val="{FONT}"/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFF2F2F2"/><bgColor indexed="64"/></patternFill></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="{}">"#,
        styles.len()
    );
    for style in styles {
        let format = match formats.iter().position(|f| *f == style.format) {
            Some(at) => OWN + at,
            None => 0,
        };
        let (font, fill) = if style.head { (1, 2) } else { (0, 0) };
        let wrap = if style.wrapped {
            r#" wrapText="1""#
        } else {
            ""
        };
        let _ = write!(
            out,
            r#"<xf numFmtId="{format}" fontId="{font}" fillId="{fill}" borderId="0" xfId="0" applyNumberFormat="1" applyFont="1" applyFill="1" applyAlignment="1"><alignment vertical="top"{wrap}/></xf>"#
        );
    }
    out.push_str(r#"</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#);
    out
}
