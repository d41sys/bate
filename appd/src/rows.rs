//! A table of which every row is asked the same thing (`core::rows`): reading it from the
//! person's file, and writing it with the answers to a new one. The file that was read is never
//! written to.

use crate::precheck::{self, Checked};
use crate::store::Store;
use crate::store::rows::Run;
use crate::{paths, sys};
use proto::rows::Table;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Longer than the engine program itself reads, so that it says why it stopped.
const WAIT: Duration = Duration::from_secs(60);
/// The most bytes of the name of the file that was read in the name of the new one.
const MAX_STEM: usize = 120;

/// The table in the file at `path`. The engine program reads it, in a process that may open
/// nothing else: a workbook is a zip of XML from anywhere. An error is a sentence for the person.
pub fn read(path: &str) -> Result<Table, String> {
    if !Path::new(path).is_absolute() {
        return Err("The path of the file must be a full one.".to_owned());
    }
    let mut command = Command::new(proto::engine_program());
    command.arg(proto::rows::ARG).arg(path).current_dir("/");
    let most = proto::rows::MAX_PRINTED + 1;
    let broken = |why: String| format!("The file could not be read: {why}.");
    match precheck::run(command, &AtomicBool::new(false), WAIT, most) {
        Ok(Checked::Passed(json)) => serde_json::from_str(&json).map_err(|e| broken(e.to_string())),
        Ok(Checked::Stopped {
            output,
            exited: true,
            ..
        }) if !output.is_empty() => Err(output),
        Ok(Checked::Stopped { how, .. }) => Err(broken(how)),
        Err(e) => Err(broken(e.to_string())),
    }
}

/// One cell as it is written in a CSV file.
fn cell(text: &str) -> String {
    if text.contains(['"', ',', ';', '\t', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

/// An answer that a spreadsheet would work out as a formula, with the apostrophe before it that
/// makes it text. A plain number, as `-5` or `+1,5 %`, is left as it is.
fn guarded(answer: &str) -> String {
    let formula = answer.starts_with(['=', '+', '-', '@', '\t', '\r', '＝', '＋', '－', '＠']);
    if formula && !is_number(answer) {
        format!("'{answer}")
    } else {
        answer.to_owned()
    }
}

fn is_number(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let digits = digits.strip_suffix('%').unwrap_or(digits).trim_end();
    digits.starts_with(|c: char| c.is_ascii_digit())
        && digits.ends_with(|c: char| c.is_ascii_digit())
        && digits
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
}

/// Writes the table of `run` with its new column to `exports/` in the service's home, where the
/// exports of chats are, and returns its path. A row with no answer yet has an empty cell there.
pub fn save(store: &Store, run: &Run, now: u64) -> io::Result<String> {
    use std::os::unix::fs::OpenOptionsExt;

    let dir = paths::home().join("exports");
    sys::create_private_dir(&dir)?;
    let stem = Path::new(&run.file).file_stem().unwrap_or_default();
    let stem = stem.to_string_lossy();
    let stem = &stem[..stem.floor_char_boundary(MAX_STEM)];
    let mut at = now;
    let (path, file) = loop {
        let path = dir.join(format!("bate-rows-{stem}-{at}.csv"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => at += 1,
            Ok(file) => break (path, file),
            Err(e) => return Err(e),
        }
    };
    let written = write(store, run, io::BufWriter::new(file));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(path.to_string_lossy().into_owned())
}

fn write(store: &Store, run: &Run, mut out: impl Write) -> io::Result<()> {
    let sign = if run.semicolons { ";" } else { "," };
    let line = |cells: &[String], last: &str| {
        let cells: Vec<String> = (cells.iter().map(|c| cell(c)))
            .chain([cell(&guarded(last))])
            .collect();
        format!("{}\r\n", cells.join(sign))
    };
    // Without the mark at its start, Excel reads the file in an old encoding.
    out.write_all("\u{feff}".as_bytes())?;
    out.write_all(line(&run.columns, &run.column).as_bytes())?;
    let mut done = Ok(());
    store
        .each_row(run.id, |cells, answer| {
            if done.is_ok() {
                done = out.write_all(line(&cells, &answer.unwrap_or_default()).as_bytes());
            }
        })
        .map_err(io::Error::other)?;
    done.and_then(|()| out.flush())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_no_formula_and_a_number_stays_one() {
        for formula in ["=1+1", "+cmd", "-5+3", "@SUM(A1)", "\tx", "-", "＝1", "-x5"] {
            assert_eq!(guarded(formula), format!("'{formula}"));
        }
        for plain in ["-5", "+1,5 %", "-1.200,50", "a=b", "", "5-3"] {
            assert_eq!(guarded(plain), plain);
        }
    }
}
