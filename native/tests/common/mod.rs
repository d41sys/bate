//! The page's stylesheets, read as data: what a property of a rule is, with the tokens put in.
//! A test that compares the window with this fails when the stylesheet moves and the window does not.
#![allow(dead_code)]

use std::collections::HashMap;

pub const TOKENS: &str = include_str!("../../../window/ui/src/tokens.css");
pub const STYLE: &str = include_str!("../../../window/ui/src/style.css");

/// The declarations `--name: value;` of the block that starts at `from` and ends at its brace.
pub fn declarations(from: usize) -> HashMap<String, String> {
    let rest = &TOKENS[from..];
    let end = rest.find('}').expect("the block ends");
    let mut out = HashMap::new();
    for line in rest[..end].lines() {
        let line = line.trim();
        let Some(body) = line.strip_prefix("--") else {
            continue;
        };
        let Some((name, value)) = body.split_once(':') else {
            continue;
        };
        let value = value
            .split("/*")
            .next()
            .unwrap_or("")
            .trim()
            .trim_end_matches(';');
        out.insert(name.trim().to_owned(), value.trim().to_owned());
    }
    out
}

pub fn light() -> HashMap<String, String> {
    declarations(TOKENS.find(":root {").expect("the light block") + ":root {".len())
}

pub fn dark() -> HashMap<String, String> {
    let media = TOKENS
        .find("prefers-color-scheme: dark")
        .expect("the dark block");
    let at = media + TOKENS[media..].find(":root {").expect("its root") + ":root {".len();
    declarations(at)
}

/// The value of `property` in the first rule of `style.css` whose selector is exactly `selector`.
pub fn rule(selector: &str, property: &str) -> String {
    let head = format!("{selector} {{");
    let line = STYLE
        .lines()
        .find(|l| l.starts_with(&head))
        .unwrap_or_else(|| panic!("no rule `{selector}` in the stylesheet"));
    let body = &line[head.len()..line.rfind('}').expect("a one-line rule")];
    body.split(';')
        .filter_map(|d| d.split_once(':'))
        .find(|(name, _)| name.trim() == property)
        .map(|(_, value)| value.trim().to_owned())
        .unwrap_or_else(|| panic!("`{selector}` has no `{property}`"))
}

/// The `padding` of a rule above and below, and at the sides; one value is both.
pub fn pad2(selector: &str) -> (f32, f32) {
    let p = words(&rule(selector, "padding"));
    (px(&p[0]), px(p.last().expect("a value")))
}

/// The words of a value that are not inside brackets: `var(--a) var(--b)` is two.
pub fn words(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut depth, mut word) = (0, String::new());
    for c in value.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if c.is_whitespace() && depth == 0 {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// A length in px: `12px`, `var(--space-3)`, or `calc(var(--a) * 8 + var(--b))`, worked out left to right.
pub fn px(value: &str) -> f32 {
    let value = value.trim();
    if let Some(inner) = value
        .strip_prefix("calc(")
        .and_then(|v| v.strip_suffix(')'))
    {
        let w = words(inner);
        let mut total = px(&w[0]);
        for pair in w[1..].chunks(2) {
            let n = px(&pair[1]);
            match pair[0].as_str() {
                "+" => total += n,
                "-" => total -= n,
                "*" => total *= n,
                "/" => total /= n,
                op => panic!("`{op}` in `{value}`"),
            }
        }
        return total;
    }
    if let Some(name) = value
        .strip_prefix("var(--")
        .and_then(|v| v.strip_suffix(')'))
    {
        return px(&light()[name]);
    }
    if let Some(n) = value.strip_suffix("px") {
        return n.parse().unwrap_or_else(|_| panic!("`{value}`"));
    }
    value
        .parse()
        .unwrap_or_else(|_| panic!("`{value}` is not a length"))
}
