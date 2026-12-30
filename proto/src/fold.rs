//! The one rule by which text is matched whatever its case and marks: lower case, decomposed,
//! without combining marks, `đ` as `d`. `ca phe` finds `cà phê`, composed or not.

use unicode_normalization::char::decompose_canonical;

pub use unicode_normalization::char::is_combining_mark as is_mark;

/// `text` as it is matched.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        push(c, &mut out);
    }
    out
}

/// Puts what `c` is matched as at the end of `out`: nothing for a mark. A caller that must find
/// the place in the text again folds it one character at a time.
pub fn push(c: char, out: &mut String) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
        return;
    }
    for lower in c.to_lowercase() {
        decompose_canonical(lower, |part| {
            if !is_mark(part) {
                out.push(if part == 'đ' { 'd' } else { part });
            }
        });
    }
}
