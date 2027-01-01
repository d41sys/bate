//! What an `@` in the message box calls up: the files and folders the bot works with, by a part of
//! their name (`find_files`). The one chosen is in the message as an attached file is, by where it
//! is: nothing is copied. The focus stays in the box, as for the list of a `/` (`slash`).

use crate::app::{App, BOX, COMPOSER};
use crate::controls::{self, Moves, words};
use crate::icons::{Glyph, sign};
use crate::room::without_mention;
use crate::tokens::*;
use crate::view::over_box;
use proto::fold::fold;
use serde::Deserialize;
use serde_json::json;
use weft::{Act, Align, Cursor, El, Justify, KeyEvent, Role, col};

type V = El<App>;

/// The list over the box.
pub const LIST: &str = "at-list";
/// What the service found last.
const FOUND: &str = "at:files";
/// How long typing pauses before the service is asked, in seconds.
const PAUSE: f32 = 0.12;
/// The most lines seen at once: the half of one says that there are more under it.
const SEEN: f32 = 8.5;
/// How much sooner the folder is cut than the name (as in `slash`).
const GIVES_WAY: f32 = 1e6;
/// The longest name that is looked for: what is longer is a sentence.
const LONGEST: usize = 80;

#[derive(Debug, Clone, Deserialize)]
struct Found {
    files: Vec<File>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    path: String,
    name: String,
    folder: String,
    is_dir: bool,
}

#[derive(Default)]
pub struct Page {
    /// The `@` that is typed at: where it is in the box's words, and where what follows it ends.
    word: Option<(usize, usize)>,
    /// The line the keys and the pointer are on.
    at: usize,
    pointer: Moves,
}

/// Where the caret is after the box's words went from `old` to `new` by one change.
fn caret(old: &str, new: &str) -> usize {
    let same = (old.chars().zip(new.chars()))
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let at = same + new.len().saturating_sub(old.len());
    // Words that took the place of others end where what follows them begins.
    match new.is_char_boundary(at) {
        true => at,
        false => new.len(),
    }
}

/// The `@` before `caret` that begins a word, and where what was typed after it ends.
fn word_at(text: &str, caret: usize) -> Option<(usize, usize)> {
    let before = &text[..caret];
    let at = before.rfind('@')?;
    let typed = &before[at + 1..];
    let begins = (before[..at].chars().last()).is_none_or(|c| c.is_whitespace() || c == '(');
    (begins && typed.len() <= LONGEST && !typed.contains('\n') && !typed.starts_with(' '))
        .then_some((at, caret))
}

/// The box's words become `new`, and the app has the ones before still.
pub fn typed(app: &mut App, act: &mut Act, new: &str) {
    let word = word_at(new, caret(&app.text, new)).filter(|_| app.editing.is_none());
    app.at_files = Page {
        word,
        ..Page::default()
    };
    if word.is_some() {
        act.after(FOUND, PAUSE, |app: &mut App, _| ask(app));
    }
}

fn ask(app: &mut App) {
    let (Some(query), Some(bot)) = (query(app), app.state.open.as_ref().map(|o| &o.bot)) else {
        return;
    };
    let fields = json!({"bot": bot, "query": query});
    app.read_now(FOUND, "find_files", fields);
}

fn query(app: &App) -> Option<&str> {
    let (at, end) = app.at_files.word?;
    app.text.get(at + 1..end)
}

/// What is in the list: of the files the service found last, those that what is typed now still
/// names. None, and there is no list.
fn files(app: &App) -> Vec<File> {
    let Some(query) = query(app).map(fold) else {
        return Vec::new();
    };
    let found: Option<Found> = app.state.pages.value(FOUND);
    let mut files = found.map_or_else(Vec::new, |found| found.files);
    files.retain(|f| fold(&format!("{}/{}", f.folder, f.name)).contains(&query));
    files
}

/// A key pressed in the box before the box reads it. True when the list took it.
pub fn key(app: &mut App, act: &mut Act, ev: &KeyEvent) -> bool {
    let m = ev.mods;
    if m.alt || m.cmd || m.ctrl || m.shift || app.at_files.word.is_none() {
        return false;
    }
    let files = files(app);
    if files.is_empty() {
        return false;
    }
    let at = app.at_files.at.min(files.len() - 1);
    let by = match ev.key.as_str() {
        "ArrowDown" => 1,
        "ArrowUp" => files.len() - 1,
        "Enter" | "Tab" => {
            pick(app, act, &files[at].path);
            return true;
        }
        "Escape" => {
            app.at_files.word = None;
            return true;
        }
        _ => return false,
    };
    app.at_files.at = (at + by) % files.len();
    act.scroll_into_view(line_key(&files[app.at_files.at].path));
    true
}

/// A file is chosen: what was typed of it goes, and it is in the message.
fn pick(app: &mut App, act: &mut Act, path: &str) {
    let Some((at, end)) = app.at_files.word.take() else {
        return;
    };
    let words = without_mention(&app.text, at, end);
    app.type_composer(&words);
    act.focus(COMPOSER);
    act.set_caret(COMPOSER, at);
    let there = |f: &crate::state::Attachment| f.path.as_deref() == Some(path);
    if !app.state.files.iter().any(there) {
        app.state.attach_again(path);
    }
}

/// The key of the line of the file at `path`.
pub fn line_key(path: &str) -> String {
    format!("at-{path}")
}

/// The list, when what is typed calls for one.
pub fn view(app: &App, k: &Tokens) -> Option<V> {
    app.at_files.word?;
    let files = files(app);
    if files.is_empty() {
        return None;
    }
    let at = app.at_files.at.min(files.len() - 1);
    let list = col().scroll_y().max_h(SPACE_2 + SEEN * CONTROL_H).children(
        files
            .iter()
            .enumerate()
            .map(|(i, f)| line(f, i, at == i, k)),
    );
    Some(over_box(
        k,
        BOX,
        LIST,
        "Files",
        |app| app.at_files.word = None,
        list,
    ))
}

/// A line of the list: the file, and the folder it is in, which gives way first.
fn line(file: &File, i: usize, chosen: bool, k: &Tokens) -> V {
    let quiet = if chosen { k.fg } else { k.fg_muted };
    let glyph = match file.is_dir {
        true => Glyph::Folder,
        false => Glyph::FileText,
    };
    let path = file.path.clone();
    weft::row()
        .key(line_key(&path))
        .role(Role::Option)
        .label(format!("{}, in {}", file.name, file.folder))
        .selected(chosen)
        .shrink(0.0)
        .w_full()
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .gap(SPACE_2)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .children(chosen.then(|| controls::chosen(k, LIST, &line_key(&path))))
        .child(
            weft::row()
                .min_w(0.0)
                .gap(SPACE_2)
                .align(Align::Center)
                .child(sign(glyph, SIZE_UI, quiet).shrink(0.0))
                .child(
                    words(file.name.as_str(), SIZE_UI, LEADING, k.fg)
                        .min_w(0.0)
                        .max_lines(1),
                ),
        )
        .child(
            words(file.folder.as_str(), SIZE_SMALL, LEADING_SMALL, quiet)
                .min_w(0.0)
                .shrink(GIVES_WAY)
                .max_lines(1),
        )
        .cursor(Cursor::Pointer)
        .on_pointer_move_with(move |app: &mut App, act, _| {
            if app.at_files.pointer.moved(act) {
                app.at_files.at = i;
            }
        })
        .on_press_with(move |app: &mut App, act| pick(app, act, &path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_at_that_begins_a_word_calls_for_files_and_one_in_an_address_does_not() {
        let word = |old: &str, new: &str| word_at(new, caret(old, new));
        assert_eq!(word("see @re", "see @rep"), Some((4, 8)));
        assert_eq!(word("@rr", "@rrr"), Some((0, 4)));
        assert_eq!(word("see @rp now", "see @rep now"), Some((4, 7)));
        assert_eq!(word("@rep", "@re"), Some((0, 3)));
        assert_eq!(word("é ", "é @"), Some((3, 4)));
        for new in ["ada@rep", "@ rep", "@re\n"] {
            assert_eq!(word(&new[..new.len() - 1], new), None, "{new:?}");
        }
    }
}
