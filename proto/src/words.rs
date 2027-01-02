//! The person's own words: names and terms a recognizer hears wrong, each with what is heard in
//! its place when the person says so. One rule for the window, the service and the engine: what
//! may be on the list, and how a finished text is put right.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cmp::Reverse;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// How many words are kept.
pub const MOST: usize = 200;
/// How many characters a word, or what is heard in its place, may have.
pub const LONGEST: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    pub word: String,
    /// What is heard in its place, and replaced by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard: Option<String>,
}

/// The entry of `word` and `heard` as it is kept, or what is wrong with it beside the words in
/// `kept`. `was` is the entry it is instead of.
pub fn checked(word: &str, heard: &str, kept: &[Word], was: Option<&Word>) -> Result<Word, String> {
    let (word, heard) = (tidy(word), tidy(heard));
    if word.is_empty() {
        return Err("Write the word.".into());
    }
    for text in [&word, &heard] {
        if text.chars().count() > LONGEST {
            return Err(format!("This is too long: at most {LONGEST} characters."));
        }
        if !text.is_empty() && !text.chars().any(char::is_alphanumeric) {
            return Err(format!("“{text}” has no letter and no digit."));
        }
    }
    if word == heard {
        return Err("What is heard is the same as the word.".into());
    }
    if was.is_none() && kept.len() >= MOST {
        return Err(format!(
            "The list is full: at most {MOST} words. Remove one first."
        ));
    }
    let same_word = folded(&word);
    let same_heard = (!heard.is_empty()).then(|| folded(&heard));
    for other in kept.iter().filter(|other| Some(*other) != was) {
        let other_word = folded(&other.word);
        let other_heard = other.heard.as_deref().map(folded);
        if same_heard.is_some() && same_heard == other_heard {
            return Err(format!(
                "“{heard}” is replaced by “{}” already.",
                other.word
            ));
        }
        if same_word == other_word && (same_heard.is_none() || other_heard.is_none()) {
            return Err(format!("“{}” is on the list already.", other.word));
        }
        // One replacement is never the start of another. An entry that only sets the capitals of
        // its own word starts none.
        if same_heard.as_ref() == Some(&other_word) && same_word != other_word {
            return Err(format!(
                "“{}” is a word on the list, so it cannot be replaced.",
                other.word
            ));
        }
        if other_heard.as_ref() == Some(&same_word) && same_word != other_word {
            return Err(format!(
                "“{word}” is itself replaced by “{}” on the list.",
                other.word
            ));
        }
    }
    Ok(Word {
        word,
        heard: (!heard.is_empty()).then_some(heard),
    })
}

/// The order the words are listed in.
pub fn sort(words: &mut [Word]) {
    words.sort_by_cached_key(|w| (folded(&w.word), w.heard.as_deref().map(folded)));
}

/// What a recognizer is told to expect, each once. It may take fewer than there are, so the words
/// with nothing heard in their place, which nothing else helps, come first.
pub fn expected(words: &[Word]) -> Vec<&str> {
    let (known, replaced): (Vec<&Word>, Vec<&Word>) = words.iter().partition(|w| w.heard.is_none());
    let mut said: Vec<&str> = Vec::with_capacity(words.len());
    for word in known.into_iter().chain(replaced) {
        if !said.contains(&word.word.as_str()) {
            said.push(&word.word);
        }
    }
    said
}

/// `text` with every whole word that is heard in the place of one of `words` replaced by it, in any
/// case, the longest first. It goes over the text once: what it put in is not looked at again.
pub fn replaced<'a>(words: &[Word], text: &'a str) -> Cow<'a, str> {
    Rules::new(words).map_or(Cow::Borrowed(text), |rules| rules.applied(text))
}

/// The same for the text of a recording: its first line, which says what the text is of, and the
/// time each line starts with stay as they are.
pub fn replaced_in_recording<'a>(words: &[Word], text: &'a str) -> Cow<'a, str> {
    let Some(rules) = Rules::new(words) else {
        return Cow::Borrowed(text);
    };
    let mut lines = text.split('\n');
    let mut out = lines.next().unwrap_or_default().to_owned();
    for line in lines {
        out.push('\n');
        match line.split_once("] ") {
            Some((time, said)) => {
                out.push_str(time);
                out.push_str("] ");
                out.push_str(&rules.applied(said));
            }
            None => out.push_str(line),
        }
    }
    Cow::Owned(out)
}

/// What to look for, the longest first, and what to put there. A word that is right already is
/// looked for too, and stays: with “Tao” for “Tao Nguyen”, “Tao Nguyen” is not made longer.
struct Rules<'a>(Vec<(Vec<char>, Option<&'a str>)>);

impl<'a> Rules<'a> {
    fn new(words: &'a [Word]) -> Option<Self> {
        if words.iter().all(|w| w.heard.is_none()) {
            return None;
        }
        let heard = words
            .iter()
            .filter_map(|w| Some((w.heard.as_deref()?, Some(w.word.as_str()))));
        let right = words.iter().map(|w| (w.word.as_str(), None));
        let mut rules: Vec<_> = heard
            .chain(right)
            .map(|(look, put)| (Letters::of(look).letters, put))
            .collect();
        // Of two as long as each other the replacement stays first.
        rules.sort_by_key(|(look, _)| Reverse(look.len()));
        Some(Self(rules))
    }

    fn applied<'t>(&self, text: &'t str) -> Cow<'t, str> {
        let said = Letters::of(text);
        let mut out = String::new();
        let (mut at, mut done) = (0, 0);
        while at < said.letters.len() {
            let found = (self.0.iter()).find(|(look, _)| {
                said.letters[at..].starts_with(look) && said.edge(at) && said.edge(at + look.len())
            });
            let Some((look, put)) = found else {
                at += 1;
                continue;
            };
            if let Some(word) = put {
                out.push_str(&text[done..said.from[at]]);
                out.push_str(word);
                done = said.from[at + look.len()];
            }
            at += look.len();
        }
        if done == 0 {
            return Cow::Borrowed(text);
        }
        out.push_str(&text[done..]);
        Cow::Owned(out)
    }
}

/// A text as it is compared: accents apart from their letters, small letters, one space for any
/// run of them, and a Vietnamese tone in one place ("hòa" is "hoà").
struct Letters {
    letters: Vec<char>,
    /// The byte in the text at which what each letter is part of starts (a letter with its
    /// accents, a run of spaces), and the text's end.
    from: Vec<usize>,
}

impl Letters {
    fn of(text: &str) -> Self {
        let mut letters = Vec::with_capacity(text.len());
        let mut from = Vec::with_capacity(text.len() + 1);
        let mut chars = text.char_indices().peekable();
        while let Some((start, first)) = chars.next() {
            let space = first.is_whitespace();
            let mut end = start + first.len_utf8();
            while let Some((at, next)) = chars.next_if(|(_, next)| {
                if space {
                    next.is_whitespace()
                } else {
                    is_combining_mark(*next)
                }
            }) {
                end = at + next.len_utf8();
            }
            if space {
                letters.push(' ');
            } else {
                let parts = text[start..end].nfd().flat_map(char::to_lowercase);
                letters.extend(parts.map(|c| if c == '’' { '\'' } else { c }));
            }
            from.resize(letters.len(), start);
        }
        // The tone of oa, oe and uy is written on either letter: here on the second.
        for at in 2..letters.len() {
            let pair = (letters[at - 2], letters[at]);
            if matches!(pair, ('o', 'a' | 'e') | ('u', 'y'))
                && is_tone(letters[at - 1])
                && !letters.get(at + 1).is_some_and(|c| is_combining_mark(*c))
            {
                letters.swap(at - 1, at);
                from[at - 1] = from[at];
            }
        }
        from.push(text.len());
        Self { letters, from }
    }

    /// Whether a word can begin or end before the letter `at`.
    fn edge(&self, at: usize) -> bool {
        if at == 0 || at == self.letters.len() {
            return true;
        }
        if self.from[at - 1] == self.from[at] {
            return false;
        }
        let (before, after) = (self.letters[at - 1], self.letters[at]);
        !(in_word(before) && in_word(after)) || unspaced(before) || unspaced(after)
    }
}

/// One of the five tone marks of Vietnamese.
fn is_tone(c: char) -> bool {
    matches!(c, '\u{300}' | '\u{301}' | '\u{303}' | '\u{309}' | '\u{323}')
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || is_combining_mark(c)
}

/// A letter of a script that puts no space between words: nothing in the text says where a word
/// ends, so it may end anywhere. Katakana is not one: its runs are mostly one word each. Nor are
/// the two sound marks it shares with Hiragana.
fn unspaced(c: char) -> bool {
    matches!(c,
        '\u{0E00}'..='\u{0EFF}' // Thai, Lao
        | '\u{1000}'..='\u{109F}' // Myanmar
        | '\u{1780}'..='\u{17FF}' // Khmer
        | '\u{3005}' | '\u{3041}'..='\u{3098}' | '\u{309B}'..='\u{309F}' // Hiragana
        | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{20000}'..='\u{323AF}' // Han
    )
}

/// The words with one space between them and none round them, each accent in its letter.
fn tidy(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words
        .join(" ")
        .nfc()
        .filter(|c| !c.is_control())
        .collect::<String>()
}

/// What two entries are the same by.
fn folded(text: &str) -> String {
    Letters::of(text).letters.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Thảo<Tao` is “Thảo” for what is heard as “Tao”; with no `<`, only the word.
    fn list(entries: &[&str]) -> Vec<Word> {
        let mut kept = Vec::new();
        for entry in entries {
            let (word, heard) = entry.split_once('<').unwrap_or((entry, ""));
            let new = checked(word, heard, &kept, None).unwrap();
            kept.push(new);
        }
        kept
    }

    fn decomposed(text: &str) -> String {
        text.nfd().collect()
    }

    #[test]
    fn a_replacement_takes_a_whole_word_in_any_case_and_never_a_part_of_one() {
        let words = list(&["Thảo<tao", "Bate<bait"]);
        for (said, right) in [
            (
                "Tao, call TAO. (tao) “Tao”!",
                "Thảo, call Thảo. (Thảo) “Thảo”!",
            ),
            ("tao's bait-and-tackle", "Thảo's Bate-and-tackle"),
            (
                "taoist Bhutao tao2 tao_x baited",
                "taoist Bhutao tao2 tao_x baited",
            ),
            ("tạo Tao\u{301}", "tạo Tao\u{301}"),
            ("", ""),
        ] {
            assert_eq!(replaced(&words, said), right);
        }
        assert!(matches!(replaced(&words, "nothing here"), Cow::Borrowed(_)));
    }

    #[test]
    fn accents_match_however_they_are_written_and_the_rest_of_the_text_is_untouched() {
        let words = list(&["Nguyễn Thảo<nguyên thạo"]);
        let said = "chị nguyên thạo đến rồi";
        let rest = decomposed("đến rồi");
        assert_eq!(replaced(&words, said), "chị Nguyễn Thảo đến rồi");
        assert_eq!(
            replaced(&words, &decomposed(said)),
            format!("{} Nguyễn Thảo {rest}", decomposed("chị"))
        );
        // Another accent is another word.
        assert_eq!(replaced(&words, "nguyen thao"), "nguyen thao");
        let typed_apart = [checked("Nguyễn", &decomposed("nguyên"), &[], None).unwrap()];
        assert_eq!(replaced(&typed_apart, "nguyên"), "Nguyễn");
    }

    #[test]
    fn a_vietnamese_tone_is_the_same_on_either_letter() {
        let words = list(&["Hoa<hòa", "Thi<thuý", "Khoe<khỏe"]);
        for (said, right) in [
            ("Hòa, hoà và HOÀ!", "Hoa, Hoa và Hoa!"),
            ("Thúy Thuý", "Thi Thi"),
            ("khoẻ khỏe", "Khoe Khoe"),
            // Another tone, another letter or a longer word is another word.
            ("hóa hoá hoằ hoàn hoa thùy", "hóa hoá hoằ hoàn hoa thùy"),
            // What is beside a match keeps the place its tone was written in.
            ("lòa hoà loà", "lòa Hoa loà"),
        ] {
            assert_eq!(replaced(&words, said), right);
            let apart = replaced(&words, &decomposed(said))
                .nfc()
                .collect::<String>();
            assert_eq!(apart, right);
        }
        assert!(checked("Hoà", "", &list(&["Hòa"]), None).is_err());
        assert!(checked("x", "thúy", &words, None).is_err());
        // The way the person writes it is the way it is put there.
        assert_eq!(replaced(&list(&["Hoà<Hòa"]), "hòa"), "Hoà");
    }

    #[test]
    fn names_of_two_words_match_over_any_space_and_the_longest_goes_first() {
        let words = list(&[
            "Thảo<tao",
            "Thảo Vân<tao van",
            "Bate Pro<bate",
            "O'Neil<oh’neil",
        ]);
        for (said, right) in [
            ("tao van and tao", "Thảo Vân and Thảo"),
            ("Tao \n van", "Thảo Vân"),
            ("tao vance", "Thảo vance"),
            ("taovan", "taovan"),
            ("Bate and bate pro", "Bate Pro and bate pro"),
            ("oh'neil", "O'Neil"),
        ] {
            assert_eq!(replaced(&words, said), right);
        }
    }

    #[test]
    fn a_script_without_spaces_matches_inside_a_line_but_not_inside_a_katakana_word() {
        let words = list(&["小張<小章", "タオ<ガオ", "สมชาย<สมชัย", "Thảo<Tao"]);
        for (said, right) in [
            ("我和小章去吃飯", "我和小張去吃飯"),
            ("ガオさんとガオス", "タオさんとガオス"),
            ("คุณสมชัยมา", "คุณสมชายมา"),
            ("Taoさん", "Thảoさん"),
        ] {
            assert_eq!(replaced(&words, said), right);
            let apart = replaced(&words, &decomposed(said))
                .nfc()
                .collect::<String>();
            assert_eq!(apart, right);
        }
    }

    #[test]
    fn a_recording_keeps_its_first_line_and_its_times() {
        let words = list(&["Thảo<tao", "twelve<12"]);
        let text =
            "[Text of a recording of tao]\n[12:34] Tao said 12\n[1:12:00] tao\n[tao has more]";
        assert_eq!(
            replaced_in_recording(&words, text),
            "[Text of a recording of tao]\n[12:34] Thảo said twelve\n[1:12:00] Thảo\n[tao has more]"
        );
    }

    #[test]
    fn an_entry_that_is_empty_too_long_twice_or_in_a_chain_is_refused() {
        let kept = list(&["Thảo<Tao", "Kubernetes<kubernetes", "Mai"]);
        let refused = |word: &str, heard: &str| checked(word, heard, &kept, None).is_err();
        assert!(refused(" \n", "x"));
        assert!(refused("?!", ""));
        assert!(refused("x", "…"));
        assert!(refused(&"a".repeat(LONGEST + 1), ""));
        assert!(refused("x", &"a".repeat(LONGEST + 1)));
        assert!(refused("x", "x"));
        // Twice: the word, what is heard, whatever the capitals and the form of the accents.
        assert!(refused("mai", ""));
        assert!(refused(&decomposed("thảo"), ""));
        assert!(refused("Dao", " TAO "));
        // A chain at either end, and the loop.
        assert!(refused("Thu", "Thảo"));
        assert!(refused("Tao", "Dao"));
        assert!(refused("Tao", "Thảo"));
        // A word may be heard wrong in more than one way, and a kept one may be changed.
        assert!(!refused("Thảo", "Dao"));
        assert!(checked("thảo", "Tao", &kept, Some(&kept[0])).is_ok());
        let full: Vec<Word> = (0..MOST)
            .map(|n| checked(&format!("w{n}"), "", &[], None).unwrap())
            .collect();
        assert!(checked("one more", "", &full, None).is_err());
        assert!(checked("changed", "", &full, Some(&full[3])).is_ok());
    }

    #[test]
    fn a_recognizer_is_told_each_word_once_and_first_those_nothing_else_helps() {
        let words = list(&["Thảo<Tao", "Thảo<Dao", "Mai"]);
        assert_eq!(expected(&words), ["Mai", "Thảo"]);
    }
}
