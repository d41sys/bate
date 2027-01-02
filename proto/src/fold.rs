//! The one rule by which text is searched whatever its case and marks: lower case, decomposed,
//! without combining marks, `đ` as `d`. `ca phe` finds `cà phê`, composed or not. And [`places`],
//! the rule by which words are forgotten, which keeps the marks.

use std::ops::Range;
use unicode_normalization::UnicodeNormalization;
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

/// `text` in lower case, each letter decomposed with its marks. Unlike [`fold`] it keeps the
/// marks: what the person has forgotten is gone for good, so `da` is not `đà`. `at` is given
/// where each letter begins, in what is returned and in `text`.
fn lowered(text: &str, mut at: impl FnMut(usize, usize)) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        at(out.len(), start);
        if c.is_ascii() && chars.peek().is_none_or(|(_, next)| next.is_ascii()) {
            out.push(c.to_ascii_lowercase());
            continue;
        }
        let mut end = start + c.len_utf8();
        while let Some((mark, next)) = chars.next_if(|&(_, c)| is_mark(c)) {
            end = mark + next.len_utf8();
        }
        let letter = text[start..end].chars().flat_map(char::to_lowercase);
        out.extend(letter.nfd());
    }
    out
}

/// Where `words` is in `text`, in any case and with its letters composed or not. A letter counts
/// with its marks. This is what `forget_memory` finds.
pub fn places(text: &str, words: &str) -> Vec<Range<usize>> {
    let words = lowered(words, |_, _| {});
    if words.is_empty() {
        return Vec::new();
    }
    let low = lowered(text, |_, _| {});
    if !low.contains(&words) {
        return Vec::new();
    }
    let mut letters = Vec::new();
    lowered(text, |at, own| letters.push((at, own)));
    letters.push((low.len(), text.len()));
    let own = |at: usize| {
        let found = letters.binary_search_by_key(&at, |(at, _)| *at);
        found.ok().map(|n| letters[n].1)
    };
    let (mut places, mut from) = (Vec::new(), 0);
    while let Some(found) = low[from..].find(&words) {
        let (start, end) = (from + found, from + found + words.len());
        if let (Some(first), Some(last)) = (own(start), own(end)) {
            places.push(first..last);
            from = end;
        } else {
            from = start + low[start..].chars().next().map_or(1, char::len_utf8);
        }
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(text: &'a str, words: &str) -> Vec<&'a str> {
        places(text, words).into_iter().map(|p| &text[p]).collect()
    }

    #[test]
    fn a_vowel_sign_is_part_of_its_letter() {
        assert!(places("का", "क").is_empty());
        assert_eq!(places("का", "का").len(), 1);
    }

    #[test]
    fn words_are_found_in_any_case_composed_or_not_and_only_with_their_own_marks() {
        let apart = |text: &str| text.nfd().collect::<String>();
        let text = "Ở Đà Lạt, ĐÀ LẠT.";
        assert_eq!(found(text, "đà lạt"), ["Đà Lạt", "ĐÀ LẠT"]);
        assert_eq!(found(text, &apart("Đà lạt")), ["Đà Lạt", "ĐÀ LẠT"]);
        assert_eq!(
            found(&apart(text), "đà lạt"),
            [apart("Đà Lạt"), apart("ĐÀ LẠT")]
        );
        assert_eq!(found("ÁNH", "ánh"), ["ÁNH"]);
        // The marks of one letter in another order are the same letter.
        assert_eq!(found("o\u{302}\u{323}", "ộ"), ["o\u{302}\u{323}"]);
        for other in ["đa lat", "đà la", "ở đa"] {
            assert!(found(&apart(text), other).is_empty(), "{other}");
            assert!(found(text, other).is_empty(), "{other}");
        }
        assert!(found("anything", "").is_empty());
        assert_eq!(found("aab", "ab"), ["ab"]);
    }
}
