//! A bot's changed files as diffs, and the comments a person writes on their lines, which go back
//! to the bot as one message (`changes.ts`; PROTOCOL.md, "Changes"). No drawing is here: the rows of
//! a unified diff, the comments, and the words of the message.

use serde::{Deserialize, Serialize};

/// What a row of a diff is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A hunk's header (`@@ -3,4 +3,4 @@`).
    Hunk,
    Context,
    Add,
    Del,
}

impl Kind {
    /// The sign a line starts with in the diff.
    fn sign(self) -> char {
        match self {
            Kind::Add => '+',
            Kind::Del => '-',
            Kind::Hunk | Kind::Context => ' ',
        }
    }
}

/// One row of a diff: a hunk's header, or a line that is kept, added or removed, with its numbers in
/// the old and the new file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: Kind,
    pub text: String,
    pub old: Option<u32>,
    pub now: Option<u32>,
}

impl Row {
    pub fn is_line(&self) -> bool {
        self.kind != Kind::Hunk
    }

    /// The number the row's button names: the new file's, else the old one's.
    pub fn number(&self) -> Option<u32> {
        self.now.or(self.old)
    }
}

/// The digits at the start of `s` and what follows them.
fn number(s: &str) -> Option<(u32, &str)> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    Some((s[..end].parse().ok()?, &s[end..]))
}

/// The `,count` that may follow a hunk's first number.
fn skip_count(s: &str) -> &str {
    match s.strip_prefix(',').and_then(number) {
        Some((_, rest)) => rest,
        None => s,
    }
}

/// `@@ -old[,n] +now[,n] @@`: the numbers the hunk's first line has.
fn hunk_start(line: &str) -> Option<(u32, u32)> {
    let (old, rest) = number(line.strip_prefix("@@ -")?)?;
    let rest = skip_count(rest).strip_prefix(" +")?;
    let (now, rest) = number(rest)?;
    skip_count(rest).strip_prefix(" @@")?;
    Some((old, now))
}

/// The rows of a unified diff, from its first hunk on (the file's header lines say what the list
/// says already).
pub fn parse(diff: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let (mut old, mut now) = (0u32, 0u32);
    let mut started = false;
    for line in diff.split('\n') {
        if let Some((o, n)) = hunk_start(line) {
            started = true;
            (old, now) = (o, n);
            rows.push(Row {
                kind: Kind::Hunk,
                text: line.to_owned(),
                old: None,
                now: None,
            });
        } else if !started || line.starts_with('\\') {
            // Before the first hunk, or "\ No newline at end of file".
        } else if let Some(text) = line.strip_prefix('+') {
            rows.push(Row {
                kind: Kind::Add,
                text: text.to_owned(),
                old: None,
                now: Some(now),
            });
            now = now.saturating_add(1);
        } else if let Some(text) = line.strip_prefix('-') {
            rows.push(Row {
                kind: Kind::Del,
                text: text.to_owned(),
                old: Some(old),
                now: None,
            });
            old = old.saturating_add(1);
        } else if let Some(text) = line.strip_prefix(' ') {
            rows.push(Row {
                kind: Kind::Context,
                text: text.to_owned(),
                old: Some(old),
                now: Some(now),
            });
            old = old.saturating_add(1);
            now = now.saturating_add(1);
        }
    }
    rows
}

/// How many lines were added and how many removed.
pub fn count(rows: &[Row]) -> (usize, usize) {
    let of = |kind| rows.iter().filter(|r| r.kind == kind).count();
    (of(Kind::Add), of(Kind::Del))
}

/// Which file's numbers a comment is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    New,
    Old,
}

/// A comment on lines of one file. It holds the lines it is about, so it stays true when the file
/// changes again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub path: String,
    /// The numbers are those of the new file, or of the old one when every line is a removed one.
    pub side: Side,
    pub from: u32,
    pub to: u32,
    /// The lines, each with its sign (`+`, `-` or a space), as the diff had them.
    pub quote: String,
    pub text: String,
}

/// The comment of `text` on the rows `from` to `to` (either way round) of `rows`; none when they
/// hold no line.
pub fn comment_on(
    id: String,
    path: &str,
    rows: &[Row],
    from: usize,
    to: usize,
    text: &str,
) -> Option<Comment> {
    let (low, high) = (from.min(to), from.max(to));
    let lines: Vec<&Row> = rows
        .get(low..=high.min(rows.len().saturating_sub(1)))?
        .iter()
        .filter(|r| r.is_line())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let new: Vec<u32> = lines.iter().filter_map(|r| r.now).collect();
    let (side, numbers) = if new.is_empty() {
        (Side::Old, lines.iter().filter_map(|r| r.old).collect())
    } else {
        (Side::New, new)
    };
    let quote = lines
        .iter()
        .map(|r| format!("{}{}", r.kind.sign(), r.text))
        .collect::<Vec<_>>()
        .join("\n");
    Some(Comment {
        id,
        path: path.to_owned(),
        side,
        from: *numbers.iter().min()?,
        to: *numbers.iter().max()?,
        quote,
        text: text.to_owned(),
    })
}

/// "line 12", "lines 12-14", "removed lines 7-8".
pub fn place(side: Side, from: u32, to: u32) -> String {
    let noun = if from == to { "line" } else { "lines" };
    let numbers = if from == to {
        from.to_string()
    } else {
        format!("{from}-{to}")
    };
    let removed = if side == Side::Old { "removed " } else { "" };
    format!("{removed}{noun} {numbers}")
}

impl Comment {
    pub fn place(&self) -> String {
        place(self.side, self.from, self.to)
    }

    /// Whether `row` is among the lines the comment is about.
    pub fn covers(&self, row: &Row) -> bool {
        if !row.is_line() {
            return false;
        }
        let n = match self.side {
            Side::New => row.now,
            Side::Old => row.old,
        };
        n.is_some_and(|n| n >= self.from && n <= self.to)
            && (self.side == Side::New || row.kind == Kind::Del)
    }
}

/// A code fence longer than any run of backticks in `quote`, so that the lines cannot close it.
fn fence(quote: &str) -> String {
    let mut longest = 2;
    let mut run = 0;
    for c in quote.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    "`".repeat(longest + 1)
}

/// The one message that sends the comments to the bot: each with its file, its line numbers and the
/// lines it is about.
pub fn message(comments: &[Comment]) -> String {
    let parts: Vec<String> = comments
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let f = fence(&c.quote);
            format!(
                "{}. {}, {}:\n{f}diff\n{}\n{f}\n{}",
                i + 1,
                c.path,
                c.place(),
                c.quote,
                c.text.trim()
            )
        })
        .collect();
    let n = comments.len();
    format!(
        "Comments on your changes ({n} {}):\n\n{}",
        if n == 1 { "comment" } else { "comments" },
        parts.join("\n\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/a.ts b/a.ts\nindex 1..2 100644\n--- a/a.ts\n+++ b/a.ts\n\
@@ -3,4 +3,4 @@ function f() {\n keep\n-old one\n-old two\n+new one\n tail\n\\ No newline at end of file\n\
@@ -20,2 +20,3 @@\n x\n+y\n z\n";

    fn made(path: &str, rows: &[Row], from: usize, to: usize, text: &str) -> Comment {
        comment_on("c".to_owned(), path, rows, from, to, text).expect("a comment")
    }

    #[test]
    fn a_diffs_hunks_give_each_line_its_number_in_the_old_and_the_new_file() {
        let rows = parse(DIFF);
        let shown: Vec<String> = rows
            .iter()
            .map(|r| match r.kind {
                Kind::Hunk => "@@".to_owned(),
                k => format!(
                    "{k:?} {} {}",
                    r.old.map_or("-".to_owned(), |n| n.to_string()),
                    r.now.map_or("-".to_owned(), |n| n.to_string())
                ),
            })
            .collect();
        assert_eq!(
            shown,
            [
                "@@",
                "Context 3 3",
                "Del 4 -",
                "Del 5 -",
                "Add - 4",
                "Context 6 5",
                "@@",
                "Context 20 20",
                "Add - 21",
                "Context 21 22"
            ]
        );
        assert_eq!(count(&rows), (2, 2));
    }

    #[test]
    fn a_file_with_no_hunk_or_text_that_is_not_a_diff_has_no_rows() {
        assert!(parse("").is_empty());
        assert!(parse("diff --git a/x b/x\nBinary files a/x and b/x differ\n").is_empty());
    }

    #[test]
    fn a_comment_holds_the_lines_it_is_about_with_their_signs_and_numbers_of_the_new_file() {
        let rows = parse(DIFF);
        let c = made("src/a.ts", &rows, 4, 2, "Why?");
        assert_eq!(
            (c.path.as_str(), c.side, c.from, c.to, c.text.as_str()),
            ("src/a.ts", Side::New, 4, 4, "Why?")
        );
        assert_eq!(c.quote, "-old one\n-old two\n+new one");
        assert_eq!(c.place(), "line 4");
        assert_eq!(made("src/a.ts", &rows, 1, 5, "x").place(), "lines 3-5");
    }

    #[test]
    fn a_comment_on_removed_lines_only_is_numbered_by_the_old_file() {
        let c = made("a.ts", &parse(DIFF), 2, 3, "Keep these");
        assert_eq!((c.side, c.from, c.to), (Side::Old, 4, 5));
        assert_eq!(c.place(), "removed lines 4-5");
    }

    #[test]
    fn rows_that_are_no_line_give_no_comment() {
        assert!(comment_on("c".to_owned(), "a.ts", &parse(DIFF), 0, 0, "x").is_none());
        assert!(comment_on("c".to_owned(), "a.ts", &[], 0, 0, "x").is_none());
    }

    #[test]
    fn a_comment_marks_its_own_lines_in_its_own_files_diff() {
        let rows = parse(DIFF);
        let c = made("a.ts", &rows, 2, 3, "x");
        let marked: Vec<bool> = rows.iter().map(|r| c.covers(r)).collect();
        assert_eq!(
            marked,
            [
                false, false, true, true, false, false, false, false, false, false
            ]
        );
    }

    #[test]
    fn the_message_lists_each_comment_with_its_file_its_line_numbers_and_its_lines() {
        let rows = parse(DIFF);
        let text = message(&[
            made("src/a.ts", &rows, 4, 4, "  Use a name here.  "),
            made("src/b.ts", &rows, 7, 8, "Why add this?"),
        ]);
        assert_eq!(
            text,
            [
                "Comments on your changes (2 comments):",
                "",
                "1. src/a.ts, line 4:",
                "```diff",
                "+new one",
                "```",
                "Use a name here.",
                "",
                "2. src/b.ts, lines 20-21:",
                "```diff",
                " x",
                "+y",
                "```",
                "Why add this?",
            ]
            .join("\n")
        );
    }

    #[test]
    fn lines_with_backticks_cannot_close_the_code_fence() {
        let rows = parse("@@ -1 +1 @@\n-a\n+```js\n");
        let text = message(&[made("n.md", &rows, 1, 2, "Fence")]);
        assert!(text.contains("````diff\n-a\n+```js\n````\nFence"), "{text}");
        assert!(
            message(&[made("n.md", &rows, 1, 1, "One")])
                .starts_with("Comments on your changes (1 comment):")
        );
    }

    #[test]
    fn a_hunk_at_u32_max_saturates_line_numbers_instead_of_overflowing() {
        let diff = format!(
            "@@ -{0},3 +{0},3 @@\n-old1\n-old2\n+new1\n+new2\n ctx1\n ctx2\n",
            u32::MAX
        );
        let rows = parse(&diff);
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[1].old, Some(u32::MAX));
        assert_eq!(rows[2].old, Some(u32::MAX));
        assert_eq!(rows[3].now, Some(u32::MAX));
        assert_eq!(rows[4].now, Some(u32::MAX));
        assert_eq!((rows[5].old, rows[5].now), (Some(u32::MAX), Some(u32::MAX)));
        assert_eq!((rows[6].old, rows[6].now), (Some(u32::MAX), Some(u32::MAX)));
    }
}
