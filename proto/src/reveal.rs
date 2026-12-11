//! Text that gets a person's yes, with every character they cannot see put in plain view. A piece
//! is either plain text or one character shown as its code point (`U+200B`), with what kind of
//! character it is. Only the display changes: what runs is the text the service has, as it is.
//! The page's rule is `window/ui/src/reveal.ts`.
//!
//! Not handled: a letter that only looks like another (a Cyrillic "а" for a Latin "a") is an
//! ordinary, visible character and is shown as it is. A grant is for the exact text, so a
//! lookalike never matches a command or path that was allowed before.

/// What a piece of the text is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Plain(String),
    /// A character nobody can see, as `U+XXXX`, with the kind of character it is.
    Hidden {
        code: String,
        kind: &'static str,
    },
}

/// Each kind of character that is marked, by the ranges it covers (newline and tab are not among them).
const KINDS: [(&str, &[(u32, u32)]); 8] = [
    (
        "control character",
        &[(0x0000, 0x0008), (0x000B, 0x001F), (0x007F, 0x009F)],
    ),
    (
        "zero-width or joining character",
        &[
            (0x034F, 0x034F),
            (0x180B, 0x180F),
            (0x200B, 0x200D),
            (0x2060, 0x2064),
            (0xFE00, 0xFE0F),
            (0xFEFF, 0xFEFF),
            (0xE0100, 0xE01EF),
        ],
    ),
    (
        "character that changes the reading order",
        &[
            (0x061C, 0x061C),
            (0x200E, 0x200F),
            (0x202A, 0x202E),
            (0x2066, 0x2069),
        ],
    ),
    (
        "space that is not an ordinary space",
        &[
            (0x00A0, 0x00A0),
            (0x1680, 0x1680),
            (0x2000, 0x200A),
            (0x2028, 0x2029),
            (0x202F, 0x202F),
            (0x205F, 0x205F),
            (0x3000, 0x3000),
            (0x2800, 0x2800),
        ],
    ),
    (
        "blank letter or soft hyphen",
        &[
            (0x00AD, 0x00AD),
            (0x115F, 0x1160),
            (0x17B4, 0x17B5),
            (0x3164, 0x3164),
            (0xFFA0, 0xFFA0),
            (0x2065, 0x2065),
            (0x206A, 0x206F),
            (0xFFF9, 0xFFFC),
        ],
    ),
    (
        "format character",
        &[
            (0x0600, 0x0605),
            (0x06DD, 0x06DD),
            (0x070F, 0x070F),
            (0x0890, 0x0891),
            (0x08E2, 0x08E2),
            (0x110BD, 0x110BD),
            (0x110CD, 0x110CD),
            (0x13430, 0x1343F),
            (0x1BCA0, 0x1BCA3),
            (0x1D173, 0x1D17A),
        ],
    ),
    (
        "unassigned invisible character",
        &[(0xFFF0, 0xFFF8), (0xE0080, 0xE00FF), (0xE01F0, 0xE0FFF)],
    ),
    ("tag character", &[(0xE0000, 0xE007F)]),
];

fn kind_of(c: char) -> Option<&'static str> {
    let c = c as u32;
    KINDS
        .iter()
        .find(|(_, ranges)| ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&c)))
        .map(|(name, _)| *name)
}

/// `text` as pieces; the pieces that are not marked, put together, are the text without them.
pub fn reveal(text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut plain = String::new();
    for c in text.chars() {
        match kind_of(c) {
            None => plain.push(c),
            Some(kind) => {
                if !plain.is_empty() {
                    pieces.push(Piece::Plain(std::mem::take(&mut plain)));
                }
                pieces.push(Piece::Hidden {
                    code: format!("U+{:04X}", c as u32),
                    kind,
                });
            }
        }
    }
    if !plain.is_empty() {
        pieces.push(Piece::Plain(plain));
    }
    pieces
}

/// Whether any of `texts` holds a character that is marked.
pub fn has_hidden<'a>(texts: impl IntoIterator<Item = &'a str>) -> bool {
    texts
        .into_iter()
        .any(|t| t.chars().any(|c| kind_of(c).is_some()))
}

/// Plain-text representation where every hidden or reordering character is replaced with `[U+XXXX]`.
/// Used in channel messages (Telegram, Discord) where styled spans cannot be rendered.
pub fn mark_plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for piece in reveal(text) {
        match piece {
            Piece::Plain(s) => out.push_str(&s),
            Piece::Hidden { code, .. } => {
                out.push('[');
                out.push_str(&code);
                out.push(']');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_one_piece() {
        assert_eq!(
            reveal("ls -la\n\tdone"),
            [Piece::Plain("ls -la\n\tdone".into())]
        );
        assert!(reveal("").is_empty());
        assert!(!has_hidden(["ls -la", "café 日本語"]));
        assert_eq!(mark_plain("ls -la"), "ls -la");
    }

    #[test]
    fn a_character_nobody_can_see_is_shown_as_its_code_point_with_its_kind() {
        let pieces = reveal("rm\u{200B} -rf\u{202E}x\u{00A0}y");
        assert_eq!(
            pieces,
            [
                Piece::Plain("rm".into()),
                Piece::Hidden {
                    code: "U+200B".into(),
                    kind: "zero-width or joining character"
                },
                Piece::Plain(" -rf".into()),
                Piece::Hidden {
                    code: "U+202E".into(),
                    kind: "character that changes the reading order"
                },
                Piece::Plain("x".into()),
                Piece::Hidden {
                    code: "U+00A0".into(),
                    kind: "space that is not an ordinary space"
                },
                Piece::Plain("y".into()),
            ]
        );
        assert!(has_hidden(["fine", "a\u{200B}b"]));
        assert_eq!(
            mark_plain("rm\u{200B} -rf\u{202E}x"),
            "rm[U+200B] -rf[U+202E]x"
        );
    }

    #[test]
    fn the_pieces_that_are_not_marked_are_the_text_without_the_marked() {
        let text = "a\u{0007}b\u{E0041}c\u{FEFF}d\u{00AD}e";
        let plain: String = reveal(text)
            .into_iter()
            .filter_map(|p| match p {
                Piece::Plain(s) => Some(s),
                Piece::Hidden { .. } => None,
            })
            .collect();
        assert_eq!(plain, "abcde");
        let kinds: Vec<_> = reveal(text)
            .into_iter()
            .filter_map(|p| match p {
                Piece::Hidden { kind, .. } => Some(kind),
                Piece::Plain(_) => None,
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "control character",
                "tag character",
                "zero-width or joining character",
                "blank letter or soft hyphen",
            ]
        );
    }

    #[test]
    fn unicode_17_format_and_default_ignorable_characters_are_marked() {
        let cases = [
            ('\u{180F}', "zero-width or joining character"),
            ('\u{0600}', "format character"),
            ('\u{0605}', "format character"),
            ('\u{06DD}', "format character"),
            ('\u{070F}', "format character"),
            ('\u{0890}', "format character"),
            ('\u{0891}', "format character"),
            ('\u{08E2}', "format character"),
            ('\u{110BD}', "format character"),
            ('\u{110CD}', "format character"),
            ('\u{13430}', "format character"),
            ('\u{1343F}', "format character"),
            ('\u{1BCA0}', "format character"),
            ('\u{1BCA3}', "format character"),
            ('\u{1D173}', "format character"),
            ('\u{1D17A}', "format character"),
            ('\u{FFF0}', "unassigned invisible character"),
            ('\u{FFF8}', "unassigned invisible character"),
            ('\u{E0080}', "unassigned invisible character"),
            ('\u{E00FF}', "unassigned invisible character"),
            ('\u{E01F0}', "unassigned invisible character"),
            ('\u{E0FFF}', "unassigned invisible character"),
        ];
        for (ch, expected_kind) in cases {
            let text = format!("a{ch}b");
            let code = format!("U+{:04X}", ch as u32);
            assert!(has_hidden([text.as_str()]), "{code}");
            assert_eq!(
                reveal(&text),
                [
                    Piece::Plain("a".into()),
                    Piece::Hidden {
                        code: code.clone(),
                        kind: expected_kind,
                    },
                    Piece::Plain("b".into()),
                ],
                "{code}"
            );
            assert_eq!(mark_plain(&text), format!("a[{code}]b"));
        }
        // Adjacent visible or non-ignorable code points remain unmarked.
        for visible in [
            '\u{0606}',
            '\u{0621}',
            '\u{1810}',
            '\u{13440}',
            '\u{1BCA4}',
            '\u{1D172}',
            '\u{1D17B}',
            '\u{FFFD}',
        ] {
            let text = visible.to_string();
            assert!(!has_hidden([text.as_str()]), "U+{:04X}", visible as u32);
        }
    }
}
