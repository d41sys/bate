//! Markdown as plain words.

/// The words of `markdown`, as they are read aloud and shown in a line: no marks, no link
/// addresses and no code blocks.
pub fn readable(markdown: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut code: Option<&str> = None;
    for line in markdown.lines() {
        let line = line.trim_end();
        let fence = line.trim_start();
        if let Some(mark) = code {
            if fence.starts_with(mark) {
                code = None;
            }
            continue;
        }
        if let Some(mark) = ["```", "~~~"].into_iter().find(|m| fence.starts_with(m)) {
            code = Some(mark);
            continue;
        }
        let bare = fence.trim_matches(|c| matches!(c, '-' | '*' | '_' | ' ' | '|' | ':'));
        if bare.is_empty() {
            // A rule, a table's rule or a blank line.
            continue;
        }
        let mut words = fence;
        while let Some(rest) = words.strip_prefix('>') {
            words = rest.trim_start();
        }
        words = words.trim_start_matches('#').trim_start();
        let numbered = words.trim_start_matches(|c: char| c.is_ascii_digit());
        words = if let Some(rest) = numbered
            .strip_prefix(". ")
            .or_else(|| numbered.strip_prefix(") "))
            .filter(|_| numbered.len() < words.len())
        {
            rest
        } else {
            words
        };
        for bullet in ["- ", "* ", "+ "] {
            if let Some(rest) = words.strip_prefix(bullet) {
                words = rest;
                break;
            }
        }
        let cells: Vec<&str> = if words.contains('|') {
            words
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .collect()
        } else {
            vec![words]
        };
        out.push(unmarked(&cells.join(", ")));
    }
    out.retain(|l| !l.is_empty());
    out.join("\n").trim().to_owned()
}

/// A line of Markdown without its marks: emphasis and code marks go, a link is its words, an
/// image its description.
fn unmarked(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '!' if chars.get(i + 1) == Some(&'[') => i += 1,
            '[' => {
                // `[words](address)`: the words stay, the address goes.
                let close = chars[i..].iter().position(|c| *c == ']').map(|p| p + i);
                match close {
                    Some(c) if chars.get(c + 1) == Some(&'(') => {
                        if let Some(end) = chars[c..].iter().position(|ch| *ch == ')') {
                            out.extend(&chars[i + 1..c]);
                            i = c + end + 1;
                            continue;
                        }
                        i += 1;
                    }
                    _ => {
                        out.push('[');
                        i += 1;
                    }
                }
            }
            '*' | '`' | '~' => i += 1,
            '_' if chars.get(i + 1) == Some(&'_') => i += 2,
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out.trim().to_owned()
}
