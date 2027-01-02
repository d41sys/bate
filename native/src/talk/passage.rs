//! **Comment** on a passage of a reply: an item in the menu of the text selected in it. The
//! passage goes into the message box as a quote, after what is typed there, with the caret on the
//! line below it. Nothing is sent.
//!
//! weft hands over the words that are selected, as ⌘C copies them: a mark before an item of a list,
//! a tab between the cells of a table, a formula in a line as it is drawn.

use crate::app::{App, COMPOSER};
use crate::state::MAX_DRAFT_BYTES;
use weft::Act;

/// How many characters of a passage go into the box, as Quick Ask takes of a selected text.
const MAX_PASSAGE: usize = 10_000;

const BLANK: &str = "\n\n";
const LINE: &str = "\n";

/// Why a passage is not quoted: the service would not keep so long a draft.
pub const TOO_LONG: &str =
    "The message is too long for this passage. Send it first, or select less.";

/// The person chose Comment on `picked`, the words selected in a reply.
pub fn comment(app: &mut App, act: &mut Act, picked: &str) {
    if picked.trim().is_empty() {
        return;
    }
    let text = below(&app.text, &quoted(picked));
    if text.len() > MAX_DRAFT_BYTES {
        app.state.error = Some(TOO_LONG.to_owned());
        return;
    }
    app.type_composer(&text);
    crate::slash::changed(app);
    act.focus(COMPOSER);
    act.set_caret(COMPOSER, text.len());
}

/// `quote` in a paragraph of its own after what is `typed`, and the line for the comment.
pub(crate) fn below(typed: &str, quote: &str) -> String {
    let gap = match typed.len() - typed.trim_end_matches('\n').len() {
        _ if typed.is_empty() => "",
        0 => BLANK,
        1 => LINE,
        _ => "",
    };
    format!("{typed}{gap}{quote}\n")
}

/// Every line of `words` as a line of a quote, so that none of them reads as the person's own; a
/// passage that is too long ends in a mark.
pub(crate) fn quoted(words: &str) -> String {
    let words = words.trim_start_matches('\n').trim_end();
    let (words, cut) = match words.char_indices().nth(MAX_PASSAGE) {
        Some((at, _)) => (words[..at].trim_end(), "…"),
        None => (words, ""),
    };
    let lines: Vec<String> = words
        .lines()
        .map(|line| format!("> {line}").trim_end().to_owned())
        .collect();
    lines.join(LINE) + cut
}
