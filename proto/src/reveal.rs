//! Text that gets a person's yes, with every character they cannot see put in plain view. A piece
//! is either plain text or one character shown as its code point (`U+200B`), with what kind of
//! character it is. Only the display changes: what runs is the text the service has, as it is.
//! The page's rule is `window/ui/src/reveal.ts`.
//!
//! `reveal()` leaves visible lookalike letters (such as a Cyrillic "а" next to Latin letters) as
//! they are, because grants match exact text; [`detect_approval_warnings`] and
//! [`detect_approval_warnings_all`] flag hidden/reordering characters, Punycode labels (`xn--`),
//! and mixed-script Latin/Cyrillic/Greek lookalikes as plain-English warnings on approval cards.

const KIND_CONTROL: &str = "control character";
const KIND_ZERO_WIDTH: &str = "zero-width or joining character";
const KIND_BIDI: &str = "character that changes the reading order";
const KIND_SPACE: &str = "space that is not an ordinary space";
const KIND_BLANK: &str = "blank letter or soft hyphen";
const KIND_FORMAT: &str = "format character";
const KIND_UNASSIGNED: &str = "unassigned invisible character";
const KIND_TAG: &str = "tag character";

/// Maximum number of approval warnings returned for one question.
const MAX_APPROVAL_WARNINGS: usize = 6;

const WARN_BIDI: &str = "Contains reading-order characters that can disguise text.";
const WARN_INVISIBLE: &str = "Contains invisible or zero-width characters.";
const WARN_PUNYCODE: &str = "Contains an encoded web address (xn--) that may imitate another site.";
const WARN_MIXED_SCRIPT: &str = "Mixes Latin letters with Cyrillic or Greek lookalike letters.";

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
        KIND_CONTROL,
        &[(0x0000, 0x0008), (0x000B, 0x001F), (0x007F, 0x009F)],
    ),
    (
        KIND_ZERO_WIDTH,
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
        KIND_BIDI,
        &[
            (0x061C, 0x061C),
            (0x200E, 0x200F),
            (0x202A, 0x202E),
            (0x2066, 0x2069),
        ],
    ),
    (
        KIND_SPACE,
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
        KIND_BLANK,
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
        KIND_FORMAT,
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
        KIND_UNASSIGNED,
        &[(0xFFF0, 0xFFF8), (0xE0080, 0xE00FF), (0xE01F0, 0xE0FFF)],
    ),
    (KIND_TAG, &[(0xE0000, 0xE007F)]),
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

/// `text` with what hides in it marked as [`mark_plain`] does, or none if nothing does. For text a
/// person reads and keeps, not one they allow: spaces of other widths stay as they are, and so do
/// the joiners and selectors that other scripts and emoji are written with.
pub fn mark_unseen(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut marked = false;
    // The character before, and whether it was a tag that belongs to a flag.
    let (mut before, mut in_flag) = (None::<char>, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let other = |c: char| !c.is_ascii() && !c.is_whitespace();
        let selector = |c: char| matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}');
        let tag = kind_of(c) == Some(KIND_TAG);
        in_flag = tag && (in_flag || before == Some('\u{1F3F4}'));
        let belongs = match c {
            '\u{200C}' | '\u{200D}' => {
                before.is_some_and(|b| other(b) && (selector(b) || kind_of(b).is_none()))
                    && chars
                        .peek()
                        .is_some_and(|&n| other(n) && kind_of(n).is_none())
            }
            _ if selector(c) => before.is_some_and(|b| kind_of(b).is_none()),
            _ => in_flag,
        };
        let hides = matches!(
            kind_of(c),
            Some(KIND_CONTROL | KIND_ZERO_WIDTH | KIND_BIDI | KIND_TAG | KIND_UNASSIGNED)
        );
        if hides && !belongs {
            marked = true;
            out.push_str(&format!("[U+{:04X}]", c as u32));
        } else {
            out.push(c);
        }
        before = Some(c);
    }
    marked.then_some(out)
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

fn is_cyrillic_letter(c: char) -> bool {
    (('\u{0400}'..='\u{04FF}').contains(&c) || ('\u{0500}'..='\u{052F}').contains(&c))
        && c.is_alphabetic()
}

fn is_greek_letter(c: char) -> bool {
    ('\u{0370}'..='\u{03FF}').contains(&c) && c.is_alphabetic()
}

fn is_punycode_label(label: &str) -> bool {
    label.len() > 4
        && label.is_ascii()
        && label[..4].eq_ignore_ascii_case("xn--")
        && label[4..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && label[4..].bytes().any(|b| b.is_ascii_alphanumeric())
}

fn scan_confusables(visible: &str, has_punycode: &mut bool, has_mixed_script: &mut bool) {
    for word in visible.split_whitespace() {
        for raw_seg in word.split([
            '/', '\\', '?', '#', '&', '=', ':', '@', '(', ')', '[', ']', '{', '}', '<', '>', ',',
            ';', '"', '\'', '`',
        ]) {
            let seg = raw_seg.trim_matches(['.', '!', '|']);
            if seg.is_empty() {
                continue;
            }
            let labels: Vec<&str> = seg.split('.').filter(|l| !l.is_empty()).collect();
            let mut seg_has_latin = false;
            let mut seg_has_confusable = false;
            let mut all_host_labels = true;
            for label in &labels {
                if is_punycode_label(label) {
                    *has_punycode = true;
                }
                let latin = label.chars().any(|c| c.is_ascii_alphabetic());
                let confusable = label
                    .chars()
                    .any(|c| is_cyrillic_letter(c) || is_greek_letter(c));
                if latin && confusable {
                    *has_mixed_script = true;
                }
                seg_has_latin |= latin;
                seg_has_confusable |= confusable;
                all_host_labels &= label.chars().all(|c| c.is_alphanumeric() || c == '-');
            }
            if labels.len() >= 2 && all_host_labels && seg_has_latin && seg_has_confusable {
                *has_mixed_script = true;
            }
        }
    }
}

/// Inspects `text` for reading-order overrides, invisible/zero-width/tag characters, Punycode
/// labels (`xn--`), and mixed-script Latin/Cyrillic/Greek lookalike tokens or dotted hosts.
/// Returns plain-English warnings in deterministic order (empty for ordinary text).
pub fn detect_approval_warnings(text: &str) -> Vec<String> {
    detect_approval_warnings_all([text])
}

/// Inspects all `texts` and returns deduplicated plain-English approval warnings in deterministic
/// order, capped at [`MAX_APPROVAL_WARNINGS`].
pub fn detect_approval_warnings_all<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut has_bidi = false;
    let mut has_invisible = false;
    let mut has_punycode = false;
    let mut has_mixed_script = false;
    let mut visible = String::new();

    for text in texts {
        if text.is_empty() {
            continue;
        }
        visible.clear();
        for c in text.chars() {
            match kind_of(c) {
                None => visible.push(c),
                Some(kind) => match kind {
                    KIND_BIDI => has_bidi = true,
                    KIND_ZERO_WIDTH | KIND_TAG | KIND_BLANK | KIND_FORMAT | KIND_UNASSIGNED => {
                        has_invisible = true;
                    }
                    KIND_SPACE | KIND_CONTROL => visible.push(' '),
                    _ => {}
                },
            }
        }
        scan_confusables(&visible, &mut has_punycode, &mut has_mixed_script);
    }

    let mut warnings = Vec::new();
    if has_bidi {
        warnings.push(WARN_BIDI.to_owned());
    }
    if has_invisible {
        warnings.push(WARN_INVISIBLE.to_owned());
    }
    if has_punycode {
        warnings.push(WARN_PUNYCODE.to_owned());
    }
    if has_mixed_script {
        warnings.push(WARN_MIXED_SCRIPT.to_owned());
    }
    warnings.truncate(MAX_APPROVAL_WARNINGS);
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_hides_in_an_answer_is_marked_and_ordinary_writing_is_not() {
        for plain in [
            "Il dit\u{A0}: «\u{202F}oui\u{202F}»",
            "日本\u{3000}語",
            "👩\u{200D}💻 ❤\u{FE0F}\u{200D}🔥 1\u{FE0F}\u{20E3}",
            "می\u{200C}خواهم",
            "🏴\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
        ] {
            assert_eq!(mark_unseen(plain), None, "{plain}");
        }
        assert_eq!(
            mark_unseen("pay\u{200B} \u{202E}x a\u{200D}b\u{7}\u{E0041}").as_deref(),
            Some("pay[U+200B] [U+202E]x a[U+200D]b[U+0007][U+E0041]")
        );
        assert_eq!(
            mark_unseen("a\u{FE0F}\u{FE01}").as_deref(),
            Some("a\u{FE0F}[U+FE01]")
        );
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

    #[test]
    fn detect_approval_warnings_flags_bidi_invisible_punycode_and_mixed_script() {
        // Bidi override / direction controls.
        for ch in [
            '\u{202A}', '\u{202E}', '\u{2066}', '\u{2069}', '\u{200E}', '\u{200F}', '\u{061C}',
        ] {
            let text = format!("run safe{ch}gpj.exe");
            assert_eq!(detect_approval_warnings(&text), vec![WARN_BIDI]);
        }

        // Invisible / zero-width / variation-selector / tag characters.
        for ch in [
            '\u{200B}',
            '\u{200D}',
            '\u{2060}',
            '\u{FEFF}',
            '\u{FE0F}',
            '\u{E0100}',
            '\u{E0041}',
        ] {
            let text = format!("echo hi{ch}there");
            assert_eq!(detect_approval_warnings(&text), vec![WARN_INVISIBLE]);
        }

        // Punycode / IDN labels.
        assert_eq!(
            detect_approval_warnings("Open https://xn--80ak6aa92e.com/login"),
            vec![WARN_PUNYCODE]
        );
        assert_eq!(
            detect_approval_warnings("Sign in to sub.XN--PPLE-43D.com"),
            vec![WARN_PUNYCODE]
        );

        // Same-label Cyrillic-in-Latin (`а` is U+0430).
        assert_eq!(
            detect_approval_warnings("Open https://p\u{0430}ypal.com/signin"),
            vec![WARN_MIXED_SCRIPT]
        );
        // Same-label Cyrillic in a command token (`і` is U+0456).
        assert_eq!(
            detect_approval_warnings("g\u{0456}t status"),
            vec![WARN_MIXED_SCRIPT]
        );
        // Cross-label all-Cyrillic label next to ASCII `.com` TLD (`раураӏ.com`).
        assert_eq!(
            detect_approval_warnings(
                "Open https://\u{0440}\u{0430}\u{0443}\u{0440}\u{0430}\u{04CF}.com"
            ),
            vec![WARN_MIXED_SCRIPT]
        );
        // Greek-in-Latin (`ο` is U+03BF) and cross-label Greek next to ASCII TLD.
        assert_eq!(
            detect_approval_warnings("Open https://g\u{03BF}\u{03BF}gle.com"),
            vec![WARN_MIXED_SCRIPT]
        );
        assert_eq!(
            detect_approval_warnings("Open https://\u{03B1}\u{03B2}\u{03B3}.org/page"),
            vec![WARN_MIXED_SCRIPT]
        );
        // Cyrillic Supplement lookalikes (`ԁ` U+0501, `ԛ` U+051B, `ԝ` U+051D).
        assert_eq!(
            detect_approval_warnings("Open https://\u{0501}iscord.com"),
            vec![WARN_MIXED_SCRIPT]
        );
        assert_eq!(
            detect_approval_warnings("Open https://\u{051B}uora.com"),
            vec![WARN_MIXED_SCRIPT]
        );
        assert_eq!(
            detect_approval_warnings("Open https://\u{051D}ikipedia.org"),
            vec![WARN_MIXED_SCRIPT]
        );

        // Deduplicated and deterministic across multiple inputs, even with hidden chars inside a host.
        let combined = detect_approval_warnings_all([
            "Run rm\u{200B} -rf\u{202E}x",
            "https://p\u{200B}\u{0430}ypal.com and xn--80ak6aa92e.com",
            "https://xn--80ak6aa92e.com",
        ]);
        assert_eq!(
            combined,
            vec![WARN_BIDI, WARN_INVISIBLE, WARN_PUNYCODE, WARN_MIXED_SCRIPT]
        );
    }
}
