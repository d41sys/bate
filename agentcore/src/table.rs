//! The rows of a table in a file, for a question about each of them: a CSV file, or the first
//! sheet of an Excel workbook (`document` opens the workbook).
//!
//! The parser of CSV is our own: the rules are few, and what a person needs to be told (which
//! encoding, which line, which sign the cells are apart by) is not what a library says.

use crate::document::{self, Cell, Kind, Stop};
use proto::rows::{MAX_COLUMNS, MAX_PRINTED, MAX_ROWS, Table};

/// The table in `bytes` as JSON, or a sentence that says what to do instead.
pub fn extract(kind: Kind, bytes: &[u8]) -> Result<String, String> {
    let table = match kind {
        Kind::Sheet => sheet(bytes)?,
        _ => cells(bytes)?,
    };
    let json = serde_json::to_string(&table).map_err(|e| e.to_string())?;
    if json.len() > MAX_PRINTED {
        return Err(format!(
            "The table holds more than {} MiB of text. Take out the columns you do not need, or \
             split the file.",
            MAX_PRINTED >> 20
        ));
    }
    Ok(json)
}

fn sheet(bytes: &[u8]) -> Result<Table, String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut wide = false;
    let read = document::first_sheet(bytes, |cell| {
        match cell {
            Cell::Row(_) => rows.push(Vec::new()),
            Cell::Shows(at, _) if at >= MAX_COLUMNS => {
                wide = true;
                return Err(Stop::Full);
            }
            Cell::Shows(at, shown) => {
                if let Some(row) = rows.last_mut() {
                    row.resize(row.len().max(at + 1), String::new());
                    row[at] = shown;
                }
            }
            Cell::End => {}
        }
        Ok(())
    });
    let (sheet, sheets) = match read {
        Ok(read) => read,
        Err(_) if wide => return Err(too_wide()),
        Err(Stop::Full) => return Err("The workbook is too large. Split the file.".to_owned()),
        Err(Stop::Why(why)) => return Err(why),
    };
    Ok(Table {
        sheet: Some(sheet),
        sheets,
        ..shaped(rows)?
    })
}

fn cells(bytes: &[u8]) -> Result<Table, String> {
    const SAVE: &str = "Save it as “CSV UTF-8” and choose that file.";
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return Err(format!("The file is written in UTF-16. {SAVE}"));
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|e| {
        let line = 1
            + (bytes[..e.valid_up_to()].iter())
                .filter(|b| **b == b'\n')
                .count();
        format!("The file is not written in UTF-8 (line {line}). {SAVE}")
    })?;
    if text.contains('\0') {
        return Err(format!("The file is not plain text. {SAVE}"));
    }
    // Excel's own way to say the sign, as the first line.
    let said = ["sep=,", "sep=;", "sep=\t"].into_iter().find_map(|line| {
        let rest = text.strip_prefix(line)?;
        let rest = rest.strip_prefix('\r').unwrap_or(rest);
        Some((line.as_bytes()[4], rest.strip_prefix('\n')?))
    });
    let (sign, text) = said.unwrap_or_else(|| (sign(text), text));
    Ok(Table {
        semicolons: sign == b';',
        ..shaped(parsed(text, sign)?)?
    })
}

/// The sign that the cells of the first row are apart by: the one that is there most, outside
/// quotes.
fn sign(text: &str) -> u8 {
    let mut found = [(0usize, b','), (0, b';'), (0, b'\t')];
    let mut quoted = false;
    for byte in text.trim_start_matches(['\r', '\n']).bytes() {
        match byte {
            b'"' => quoted = !quoted,
            b'\n' | b'\r' if !quoted => break,
            _ if quoted => {}
            _ => {
                if let Some(one) = found.iter_mut().find(|(_, sign)| *sign == byte) {
                    one.0 += 1;
                }
            }
        }
    }
    // The first of equals, so a comma when there is none of them.
    let most = found.iter().map(|(n, _)| *n).max().unwrap_or_default();
    (found.iter().find(|(n, _)| *n == most)).map_or(b',', |(_, sign)| *sign)
}

/// The rows of `text`, each as long as it is in the file.
fn parsed(text: &str, sign: u8) -> Result<Vec<Vec<String>>, String> {
    let bytes = text.as_bytes();
    let (mut rows, mut row) = (Vec::new(), Vec::new());
    let mut at = 0;
    while at < bytes.len() {
        let mut cell = String::new();
        if bytes[at] == b'"' {
            let opened = at;
            at += 1;
            loop {
                let Some(end) = text[at..].find('"') else {
                    let line = 1 + text[..opened].matches('\n').count();
                    return Err(format!(
                        "The quote that opens on line {line} of the file is never closed. Close \
                         it, or save the table as CSV again."
                    ));
                };
                cell.push_str(&text[at..at + end]);
                at += end + 1;
                if bytes.get(at) != Some(&b'"') {
                    break;
                }
                cell.push('"');
                at += 1;
            }
        }
        // All of a cell without quotes, and what some programs write after the closing one.
        let end = (bytes[at..].iter())
            .position(|b| *b == sign || matches!(b, b'\n' | b'\r'))
            .map_or(bytes.len(), |n| at + n);
        cell.push_str(&text[at..end]);
        row.push(cell);
        if row.len() > MAX_COLUMNS {
            return Err(too_wide());
        }
        at = end;
        match bytes.get(at) {
            Some(b) if *b == sign => {
                at += 1;
                // The sign was the last of the file: an empty cell is after it.
                if at == bytes.len() {
                    row.push(String::new());
                }
            }
            Some(_) => {
                at += if bytes[at..].starts_with(b"\r\n") {
                    2
                } else {
                    1
                };
                rows.push(std::mem::take(&mut row));
            }
            None => {}
        }
    }
    if !row.is_empty() {
        rows.push(row);
    }
    Ok(rows)
}

fn too_wide() -> String {
    format!(
        "The table has more than {MAX_COLUMNS} columns. Take out the ones you do not need, and \
         choose the file again."
    )
}

/// The table of `rows`, whose first with content has the names. Empty rows are left out, and
/// every row gets as many cells as the widest.
fn shaped(mut rows: Vec<Vec<String>>) -> Result<Table, String> {
    rows.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    if rows.is_empty() {
        return Err("The table is empty. Choose a file with rows in it.".to_owned());
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or_default();
    if width > MAX_COLUMNS {
        return Err(too_wide());
    }
    let mut columns = rows.remove(0);
    if rows.is_empty() {
        return Err(
            "The table has one row, which is taken for the names of its columns. Choose a file \
             with rows under them."
                .to_owned(),
        );
    }
    if rows.len() > MAX_ROWS {
        return Err(format!(
            "The table has {} rows, and Bate does up to {MAX_ROWS} at a time. Split the file, and \
             choose a part of it.",
            rows.len()
        ));
    }
    columns.resize(width, String::new());
    for row in &mut rows {
        row.resize(width, String::new());
    }
    Ok(Table {
        columns,
        rows,
        ..Table::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Table {
        cells(text.as_bytes()).unwrap()
    }

    #[test]
    fn a_csv_file_keeps_quotes_line_breaks_and_vietnamese_whole() {
        let table = read(
            "\u{feff}Tên,Ghi chú,\"a \"\"b\"\", c\"\r\n\
             Phở Hòa,\"dòng 1\r\ndòng 2\",\"x, \"\"y\"\"\"\r\n\r\n,,\r\nCafé,,\"\"\r\nngắn",
        );
        assert_eq!(table.columns, ["Tên", "Ghi chú", "a \"b\", c"]);
        assert_eq!(
            table.rows,
            [
                vec!["Phở Hòa", "dòng 1\r\ndòng 2", "x, \"y\""],
                vec!["Café", "", ""],
                vec!["ngắn", "", ""],
            ]
        );
        assert!(!table.semicolons);
    }

    #[test]
    fn the_sign_between_cells_is_found() {
        let semi = read("\"a,b,c\";d\n1,5;2\n");
        assert_eq!(
            (semi.semicolons, &semi.rows),
            (true, &vec![vec!["1,5".into(), "2".into()]])
        );
        assert_eq!(read("a\tb\n1\t2").rows, [["1", "2"]]);
        assert_eq!(read("sep=;\r\na\r\n1;").rows, [["1", ""]]);
        assert_eq!(read("a\rb c\r").rows, [["b c"]]);
    }

    #[test]
    fn what_cannot_be_read_says_what_to_do() {
        let refused = |bytes: &[u8]| cells(bytes).unwrap_err();
        assert!(refused(b"a\n1\n\xe9t\xe9").contains("UTF-8 (line 3)"));
        assert!(refused(b"\xff\xfea\0").contains("UTF-16"));
        assert!(refused(b"").contains("empty"));
        assert!(refused(b"a,b\n").contains("one row"));
        assert!(refused(b"a\n\"open").contains("line 2"));
        let long = "a\n".repeat(MAX_ROWS + 2);
        assert!(refused(long.as_bytes()).contains("2001 rows"));
        assert!(refused("a,".repeat(MAX_COLUMNS).as_bytes()).contains("200 columns"));
    }

    #[test]
    fn the_first_sheet_of_a_workbook_gives_its_rows() {
        let file = document::tests::zipped(&[
            (
                "xl/workbook.xml",
                r#"<workbook><sheets><sheet name="Khách" r:id="b"/><sheet name="Two" r:id="a"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="a" Target="worksheets/sheet1.xml"/><Relationship Id="b" Target="worksheets/sheet2.xml"/></Relationships>"#,
            ),
            ("xl/worksheets/sheet1.xml", "<worksheet/>"),
            (
                "xl/worksheets/sheet2.xml",
                r#"<worksheet><sheetData><row r="2"><c r="A2" t="inlineStr"><is><t>Name</t></is></c><c r="C2" t="inlineStr"><is><t>City</t></is></c></row><row r="3"/><row r="5"><c r="A5" t="inlineStr"><is><t>a
b</t></is></c><c r="B5"><v>-5</v></c></row></sheetData></worksheet>"#,
            ),
        ]);
        let table = sheet(&file).unwrap();
        assert_eq!((table.sheet.as_deref(), table.sheets), (Some("Khách"), 2));
        assert_eq!(table.columns, ["Name", "", "City"]);
        assert_eq!(table.rows, [["a\nb", "-5", ""]]);
    }
}
