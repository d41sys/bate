//! Find in the conversation (`.find` of `Chat.tsx`): a bar over the log with a box for the words,
//! how many hits there are ("2 of 5", with "+" at 200, or "Not found"), Newer and Older, and Done.
//! The newest hit is shown first; Enter goes to the next older one, Shift+Enter to the newer.
//!
//! The page searches about 200 ms after the last key. The window has no timer to wait on, so it
//! searches on every change of the words (a reply to an older search is dropped: the newest
//! wins, as `State::read_now` has it). A hit is shown by scrolling its item into view and
//! outlining it (`.item.marked`).

use super::FIND_KEY;
use crate::app::{App, COMPOSER, Screen};
use crate::chat::Shown;
use crate::controls;
use crate::forms;
use crate::icons::{Glyph, sign_icon};
use crate::tokens::*;
use crate::view::{column_in, rows_key};
use serde::Deserialize;
use serde_json::json;
use weft::{Act, Align, El, Justify, Role, col, el, row, text, text_field};

type V = El<App>;

/// The key of the bar.
pub const BAR: &str = "find";
/// The key of its box.
pub const INPUT: &str = "find-input";

/// How many hits the service gives at most: with this many, the count says "+".
const LIMIT: usize = 200;

/// The find bar: whether it is open, the words, what was found and where in it the person is.
#[derive(Debug, Default)]
pub struct Find {
    pub open: bool,
    pub needle: String,
    /// The `seq` of each hit, newest first; none until a search has come back.
    pub hits: Option<Vec<i64>>,
    /// Which of `hits` is shown.
    pub at: usize,
    /// The item (by id) that the last jump showed: outlined.
    pub marked: Option<i64>,
    /// The hit that is shown once older pages have brought it in: the seq of it, and the oldest
    /// entry read when the last page was asked for.
    reach: Option<(i64, Option<i64>)>,
    /// A hit of another conversation (the palette's): shown as soon as that conversation is read.
    jump: Option<i64>,
    /// The words were typed in another conversation: they are searched for in this one as soon
    /// as it is known.
    stale: bool,
}

impl Find {
    /// A hit of the conversation being opened waits to be shown: the log is not sent to its end.
    pub fn reaching(&self) -> bool {
        self.jump.is_some() || self.reach.is_some()
    }

    pub(super) fn forget(&mut self) {
        self.hits = None;
        self.at = 0;
        self.marked = None;
        self.reach = None;
        self.jump = None;
        self.stale = self.open && !self.needle.trim().is_empty();
    }
}

#[derive(Deserialize)]
struct Hits {
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    seq: i64,
}

/// ⌘F: the bar opens over the conversation (the chat is shown if another screen was) and the box
/// has the focus. Words that were left in it are searched for again. False with no bot open.
pub fn open_find(app: &mut App, act: &mut Act) -> bool {
    if app.state.open.is_none() {
        return false;
    }
    if app.screen != Screen::Chat {
        app.go(Screen::Chat);
    }
    let was_open = app.talk.find.open;
    app.talk.find.open = true;
    if !was_open && !app.talk.find.needle.trim().is_empty() {
        search(app);
    }
    act.focus(INPUT);
    true
}

/// Done, or Esc in the box: the bar goes and focus returns to the composer on the chat screen.
/// The words stay for the next time; what was found does not.
pub fn close_find(app: &mut App, act: &mut Act) {
    app.talk.find.open = false;
    app.talk.find.reach = None;
    app.talk.find.hits = None;
    app.talk.find.at = 0;
    app.state.unwatch(FIND_KEY);
    if app.screen == Screen::Chat {
        act.focus(COMPOSER);
    }
}

/// The words in the box changed.
pub fn typed(app: &mut App, words: &str) {
    app.talk.find.needle = words.to_owned();
    if words.trim().is_empty() {
        app.talk.find.hits = None;
        app.talk.find.at = 0;
        app.state.unwatch(FIND_KEY);
    } else {
        search(app);
    }
}

fn search(app: &mut App) {
    let Some(open) = &app.state.open else {
        return;
    };
    let Some(conversation) = open.conversation.clone() else {
        // The conversation is not known yet: it is asked when it is.
        app.talk.find.stale = true;
        return;
    };
    let fields = json!({"bot": open.bot, "conversation": conversation,
        "text": app.talk.find.needle, "limit": LIMIT});
    // Whatever came before is forgotten, so that a late reply to an older search is not taken.
    app.state.unwatch(FIND_KEY);
    app.read_now(FIND_KEY, "search", fields);
}

/// Goes `by` hits further (1: older, -1: newer), round at the ends, and shows that hit.
pub fn step(app: &mut App, act: &mut Act, by: i32) {
    let Some(hits) = &app.talk.find.hits else {
        return;
    };
    let n = hits.len() as i32;
    if n == 0 {
        return;
    }
    let next = (app.talk.find.at as i32 + by).rem_euclid(n) as usize;
    let seq = hits[next];
    app.talk.find.at = next;
    show(app, act, seq);
}

/// The item that begins at `seq`, or the one it is part of: where a hit is in the conversation's
/// rows. The last row when `seq` is past all of them; none when there are none.
pub fn item_at(shown: &[Shown], seq: i64) -> Option<usize> {
    let last = shown.len().checked_sub(1)?;
    match shown.iter().position(|s| s.id() >= seq) {
        None => Some(last),
        Some(i) if shown[i].id() > seq && i > 0 => Some(i - 1),
        Some(i) => Some(i),
    }
}

/// The hit `seq` is in an older page than the ones read, and there is one to read.
fn needs_older(app: &App, seq: i64) -> bool {
    app.state.more && app.state.oldest.is_some_and(|oldest| oldest > seq)
}

/// Shows the item that has the hit: scrolled to and outlined, once older pages have brought it in.
fn show(app: &mut App, act: &mut Act, seq: i64) {
    if needs_older(app, seq) {
        app.talk.find.reach = Some((seq, app.state.oldest));
        app.read_older();
        return;
    }
    show_read(app, act, seq);
}

/// Shows the item that has the hit among the entries read: the oldest of them when the hit is older.
fn show_read(app: &mut App, act: &mut Act, seq: i64) {
    app.talk.find.reach = None;
    let Some(index) = item_at(&app.shown, seq) else {
        return;
    };
    app.talk.find.marked = Some(app.shown[index].id());
    act.scroll_to_row(rows_key(app), index, Align::Center);
}

/// A search hit of another place (the palette's): `conversation` of `bot` is opened and the item
/// that has `seq` is shown in it, older pages read to reach it; at once when that conversation is
/// already loaded.
pub fn reach(app: &mut App, act: &mut Act, bot: &str, conversation: &str, seq: i64) {
    let loaded_here = app.state.loaded
        && app
            .state
            .open
            .as_ref()
            .is_some_and(|o| o.bot == bot && o.conversation.as_deref() == Some(conversation));
    app.open_conversation(bot, conversation);
    if loaded_here {
        app.to_end = false;
        show(app, act, seq);
    } else {
        app.talk.find.jump = Some(seq);
    }
}

/// What came in since the last time: the search that was asked for gives its hits, and shows the
/// newest.
pub(super) fn took_in(app: &mut App, act: &mut Act) {
    if let Some(seq) = app.talk.find.jump
        && app.state.loaded
        && app
            .state
            .open
            .as_ref()
            .is_some_and(|o| o.conversation.is_some())
    {
        app.talk.find.jump = None;
        show(app, act, seq);
    }
    // A hit that waits for older pages: the next one is asked for when one came, and what is read
    // is shown when the page that was asked for did not bring anything (it was refused).
    if let Some((seq, from)) = app.talk.find.reach
        && !app.state.paging
    {
        if needs_older(app, seq) && app.state.oldest != from {
            app.talk.find.reach = Some((seq, app.state.oldest));
            app.read_older();
        } else {
            show_read(app, act, seq);
        }
    }
    if !app.talk.find.open {
        return;
    }
    if app.talk.find.stale
        && app.state.loaded
        && app
            .state
            .open
            .as_ref()
            .is_some_and(|o| o.conversation.is_some())
    {
        app.talk.find.stale = false;
        if !app.talk.find.needle.trim().is_empty() {
            search(app);
        }
    }
    if let Some(Hits { hits }) = app.state.pages.value::<Hits>(FIND_KEY) {
        // Taken once.
        app.state.unwatch(FIND_KEY);
        let seqs: Vec<i64> = hits.iter().map(|h| h.seq).collect();
        let first = seqs.first().copied();
        app.talk.find.hits = Some(seqs);
        app.talk.find.at = 0;
        if let Some(seq) = first {
            show(app, act, seq);
        }
    }
}

/// What the bar says of the hits: "2 of 5", "2 of 200+", "Not found"; nothing before a search came.
pub fn count(find: &Find) -> String {
    match &find.hits {
        None => String::new(),
        Some(hits) if hits.is_empty() => "Not found".to_owned(),
        Some(hits) => format!(
            "{} of {}{}",
            find.at + 1,
            hits.len(),
            if hits.len() == LIMIT { "+" } else { "" }
        ),
    }
}

/// `.item.marked`: a ring of `--mark` inside the item, over it.
pub fn marked(k: &Tokens) -> V {
    el().key("marked")
        .absolute()
        .left(0.0)
        .right(0.0)
        .top(0.0)
        .bottom(0.0)
        .radius(RADIUS_M)
        .border(2.0, k.mark)
}

/// `button`: a control high, on the fill of the sheet; a button that is one sign needs its label.
fn plain(k: &Tokens, key: &str, label: &str, disabled: bool) -> V {
    let b = controls::button(k, key.to_owned(), label, disabled)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .fill(k.fill())
        .justify(Justify::Center);
    if disabled {
        b
    } else {
        b.hover_fill(k.fill_hover())
    }
}

/// `.find`: the box, what it found, the two buttons that go through the hits, and Done.
pub fn bar(app: &App, k: &Tokens) -> Option<V> {
    let find = &app.talk.find;
    if !find.open {
        return None;
    }
    let none = find.hits.as_ref().is_none_or(Vec::is_empty);
    let words = text_field(INPUT)
        .label("Find in this conversation")
        .placeholder("Find in this conversation")
        .value(&find.needle)
        .on_change(|app: &mut App, _, new| typed(app, new))
        .on_key_with(|app: &mut App, act, ev| match ev.key.as_str() {
            "Enter" => {
                step(app, act, if ev.mods.shift { -1 } else { 1 });
                true
            }
            "Escape" => {
                close_find(app, act);
                true
            }
            _ => false,
        })
        .grow(1.0)
        .w(0.0)
        .h(CONTROL_H)
        .pad_xy(SPACE_3, 0.0)
        .radius(RADIUS_M)
        .fill(k.bg_field)
        .font_size(SIZE_UI)
        .line_height(LEADING)
        .color(k.fg)
        .focus_ring(k.accent);
    let newer = plain(k, "find-newer", "Newer", none)
        .child(sign_icon(Glyph::ArrowDown, k.fg))
        .on_press_with(|app: &mut App, act| step(app, act, -1));
    let older = plain(k, "find-older", "Older", none)
        .child(sign_icon(Glyph::ArrowUp, k.fg))
        .on_press_with(|app: &mut App, act| step(app, act, 1));
    let done = plain(k, "find-done", "Done", false)
        .child(
            text("Done")
                .max_lines(1)
                .font_size(SIZE_UI)
                .line_height(LEADING)
                .weight(500)
                .color(k.fg),
        )
        .on_press_with(close_find);
    let mut bar = col().key("find-box").shrink(0.0).child(column_in(
        crate::starters::lane(app),
        row()
            .key(BAR)
            .role(Role::Group)
            .label("Find")
            .gap(SPACE_2)
            .align(Align::Center)
            .pad_xy(0.0, SPACE_1)
            .child(words)
            .child(
                text(count(find))
                    .key("find-count")
                    .role(Role::Text)
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .color(k.fg_muted),
            )
            .child(newer)
            .child(older)
            .child(done),
    ));
    if let Some(message) = app.state.pages.error(FIND_KEY) {
        bar = bar.child(column_in(
            crate::starters::lane(app),
            forms::error(k, message),
        ));
    }
    Some(bar)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::Bridge;
    use crate::fixture::{Data, Fixture};
    use crate::window::{runtime, settle};
    use crate::zone::Zone;

    #[test]
    fn reach_from_another_screen_jumps_immediately_to_already_loaded_conversation() {
        let service = Fixture::start(Data::sample());
        let app = App::new(
            Bridge::start(service.socket().to_path_buf()),
            Zone::Fixed(0),
            Some(crate::app::picture_now()),
            Some("b1"),
        );
        let mut rt = runtime(app, (1180.0, 760.0), 1.0, false);
        settle(&mut rt, |a| {
            a.state.loaded
                && a.state
                    .open
                    .as_ref()
                    .is_some_and(|o| o.bot == "b1" && o.conversation.as_deref() == Some("c-b1"))
                && !a.shown.is_empty()
        });
        let target_id = rt.state().shown[0].id();

        rt.update(|app, _| app.go(Screen::Settings));
        assert_eq!(rt.state().screen, Screen::Settings);
        assert!(rt.state().state.loaded);

        rt.update(|app, act| reach(app, act, "b1", "c-b1", target_id));
        assert_eq!(rt.state().screen, Screen::Chat);
        assert!(!rt.state().to_end);
        assert_eq!(rt.state().talk.find.jump, None);
        assert_eq!(rt.state().talk.find.marked, Some(target_id));

        rt.state().bridge().stop();
    }
}
