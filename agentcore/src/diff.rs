//! A change to a text file as a unified diff, for a person to read: what an installed agent did,
//! and what a tool of ours would do, on the card that asks about it.

use std::ops::Range;

/// Unchanged lines shown on each side of a change.
const CONTEXT: usize = 3;
/// Most pairs of lines compared to find what stayed between two changes. Past it the whole
/// stretch is shown as replaced.
const MOST_PAIRS: usize = 1 << 20;

/// The end of a diff that did not fit in `cap` bytes.
pub fn cut_mark(cap: usize) -> String {
    format!("\n[diff cut at {} KiB]", cap >> 10)
}

/// The change of `path` from `old` to `new` (`None`: no such file), in at most `cap` bytes.
pub fn render(path: &str, old: Option<&str>, new: Option<&str>, cap: usize) -> String {
    let name = path.trim_start_matches('/');
    let mut out = Capped::new(cap);
    out.line(
        "",
        &old.map_or("--- /dev/null".into(), |_| format!("--- a/{name}")),
    );
    out.line(
        "",
        &new.map_or("+++ /dev/null".into(), |_| format!("+++ b/{name}")),
    );
    let old: Vec<&str> = old.map(|s| s.lines().collect()).unwrap_or_default();
    let new: Vec<&str> = new.map(|s| s.lines().collect()).unwrap_or_default();
    let changed = changes(&old, &new);
    let mut rest = &changed[..];
    while let Some((first, _)) = rest.split_first() {
        // Changes whose surroundings would touch are shown as one.
        let near =
            |pair: &[(Range<usize>, Range<usize>)]| pair[1].0.start - pair[0].0.end <= 2 * CONTEXT;
        let count = 1 + rest.windows(2).take_while(|pair| near(pair)).count();
        let (hunk, others) = rest.split_at(count);
        rest = others;
        let last = &hunk[count - 1];
        let before = first.0.start.min(CONTEXT);
        let after = (old.len() - last.0.end).min(CONTEXT);
        let from = first.0.start - before..last.0.end + after;
        let to = first.1.start - before..last.1.end + after;
        // An empty side is named by the line before it: 0 for a file that was not there.
        let start = |r: &Range<usize>| r.start + usize::from(!r.is_empty());
        out.line(
            "",
            &format!(
                "@@ -{},{} +{},{} @@",
                start(&from),
                from.len(),
                start(&to),
                to.len()
            ),
        );
        let mut at = from.start;
        for (gone, come) in hunk {
            out.lines(" ", &old[at..gone.start]);
            out.lines("-", &old[gone.clone()]);
            out.lines("+", &new[come.clone()]);
            at = gone.end;
        }
        out.lines(" ", &old[at..from.end]);
    }
    out.text
}

/// The stretches of `old` and `new` that differ, in order.
fn changes(old: &[&str], new: &[&str]) -> Vec<(Range<usize>, Range<usize>)> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[head..], &new[head..]);
    let tail = (old.iter().rev().zip(new.iter().rev()))
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (&old[..old.len() - tail], &new[..new.len() - tail]);
    if old.is_empty() && new.is_empty() {
        return Vec::new();
    }
    if old.len().saturating_mul(new.len()) > MOST_PAIRS {
        return vec![(head..head + old.len(), head..head + new.len())];
    }
    // `same[i][j]`: the most lines that `old[i..]` and `new[j..]` have in common, in order.
    let wide = new.len() + 1;
    let mut same = vec![0u32; (old.len() + 1) * wide];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            same[i * wide + j] = if old[i] == new[j] {
                same[(i + 1) * wide + j + 1] + 1
            } else {
                same[(i + 1) * wide + j].max(same[i * wide + j + 1])
            };
        }
    }
    let mut found = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        let (from, to) = (i, j);
        while i < old.len() || j < new.len() {
            if i < old.len() && j < new.len() && old[i] == new[j] {
                break;
            }
            if j == new.len()
                || (i < old.len() && same[(i + 1) * wide + j] >= same[i * wide + j + 1])
            {
                i += 1;
            } else {
                j += 1;
            }
        }
        if (from, to) != (i, j) {
            found.push((head + from..head + i, head + to..head + j));
        }
        while i < old.len() && j < new.len() && old[i] == new[j] {
            i += 1;
            j += 1;
        }
    }
    found
}

/// Lines of text that stop, with a mark that says so, before they pass `cap` bytes.
struct Capped {
    text: String,
    most: usize,
    mark: String,
    full: bool,
}

impl Capped {
    fn new(cap: usize) -> Capped {
        let mark = cut_mark(cap);
        Capped {
            text: String::new(),
            most: cap.saturating_sub(mark.len()),
            mark,
            full: false,
        }
    }

    fn lines(&mut self, prefix: &str, lines: &[&str]) {
        for line in lines {
            if self.full {
                return;
            }
            self.line(prefix, line);
        }
    }

    fn line(&mut self, prefix: &str, line: &str) {
        if self.full {
            return;
        }
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        self.text.push_str(prefix);
        self.text.push_str(line);
        if self.text.len() > self.most {
            self.text.truncate(self.text.floor_char_boundary(self.most));
            self.text.push_str(&self.mark);
            self.full = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_far_apart_are_shown_apart_and_what_stayed_is_not_shown_as_changed() {
        let old: Vec<String> = (1..=30).map(|n| format!("line {n}")).collect();
        let mut new = old.clone();
        new[1] = "SECOND".into();
        new.remove(24);
        new.insert(24, "added".into());
        new.insert(25, "added too".into());
        let shown = render(
            "/a.txt",
            Some(&old.join("\n")),
            Some(&new.join("\n")),
            1 << 16,
        );
        assert_eq!(
            shown,
            "--- a/a.txt\n+++ b/a.txt\n\
             @@ -1,5 +1,5 @@\n line 1\n-line 2\n+SECOND\n line 3\n line 4\n line 5\n\
             @@ -22,7 +22,8 @@\n line 22\n line 23\n line 24\n-line 25\n+added\n+added too\n line 26\n line 27\n line 28"
        );
    }

    #[test]
    fn a_diff_that_is_cut_says_so() {
        let shown = render("a", None, Some(&"ü".repeat(4000)), 1 << 10);
        assert!(shown.len() <= 1 << 10, "{}", shown.len());
        assert!(shown.ends_with("[diff cut at 1 KiB]"), "{shown}");
    }
}
