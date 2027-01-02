//! A table of which every row is asked the same thing: what the engine program reads out of a CSV
//! or Excel file (`agentcore __table <path>`) and hands to the service as JSON.

use serde::{Deserialize, Serialize};

/// The engine program's argument that makes it read the table in the file named after it.
pub const ARG: &str = "__table";
/// The most rows of one table, its first row with the names not counted.
pub const MAX_ROWS: usize = 2_000;
/// The most columns of one table.
pub const MAX_COLUMNS: usize = 200;
/// The most letters of a column's name.
pub const MAX_NAME: usize = 80;
/// The endings of the files a table is read from.
pub const KINDS: [&str; 4] = ["csv", "tsv", "txt", "xlsx"];
/// The most bytes the engine program prints for one table.
pub const MAX_PRINTED: usize = 4 << 20;

/// A table as it is in its file. Every row has as many cells as there are columns.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    /// The cells of its first row.
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// The sheet of a workbook that was read: its first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    /// How many sheets the workbook has; 0 for a file without sheets.
    #[serde(default)]
    pub sheets: usize,
    /// Its cells are apart by `;`, as where a comma is the sign for decimals.
    #[serde(default)]
    pub semicolons: bool,
}

/// What each column is called in a request: its own name, without the space round it. One with
/// no name is called by its place, and one whose name was there before gets a number.
pub fn names(columns: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::with_capacity(columns.len());
    for (at, column) in columns.iter().enumerate() {
        // On one line: a name is written between braces, and listed in sentences.
        let name = column.split_whitespace().collect::<Vec<_>>().join(" ");
        let name: String = name.chars().take(MAX_NAME).collect();
        let name = match name.is_empty() {
            true => format!("Column {}", at + 1),
            false => name,
        };
        let mut free = name.clone();
        let mut n = 2;
        while names.contains(&free) {
            free = format!("{name} ({n})");
            n += 1;
        }
        names.push(free);
    }
    names
}

/// The columns that `request` names in braces, each once, as their places in `names`. An error
/// is a sentence that says what to change.
pub fn used(request: &str, names: &[String]) -> Result<Vec<usize>, String> {
    let mut used = Vec::new();
    let mut rest = request;
    while let Some(open) = rest.find('{') {
        rest = &rest[open + 1..];
        // A name may hold a brace of its own, so the names are tried before the next one.
        let named = (names.iter().enumerate())
            .filter(|(_, name)| {
                (rest.strip_prefix(name.as_str())).is_some_and(|after| after.starts_with('}'))
            })
            .max_by_key(|(_, name)| name.len());
        let Some((at, name)) = named else {
            let said: String = rest.chars().take_while(|c| *c != '}').take(60).collect();
            return Err(format!(
                "The file has no column “{}”. Write a name as it is in the file, or take the \
                 braces away.",
                said.trim()
            ));
        };
        rest = &rest[name.len() + 1..];
        if !used.contains(&at) {
            used.push(at);
        }
    }
    match used.is_empty() {
        true => Err(
            "Name at least one column in braces, or every row gets the same question.".to_owned(),
        ),
        false => Ok(used),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_the_columns_it_uses_and_an_unknown_one_is_said() {
        let of = |all: &[&str]| all.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let names = names(&of(&[" Công ty ", "", "City", "City", "a}b", "a"]));
        assert_eq!(
            names,
            ["Công ty", "Column 2", "City", "City (2)", "a}b", "a"]
        );
        let used = |request: &str| used(request, &names);
        assert_eq!(
            used("{City (2)} of {Công ty}, {Công ty}: {a}b}"),
            Ok(vec![3, 0, 4])
        );
        assert!(used("{city}").unwrap_err().contains("“city”"));
        assert!(used("Find it").unwrap_err().contains("at least one"));
        assert!(used("{").is_err());
    }
}
