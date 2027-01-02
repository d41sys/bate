//! The replies the person keeps: the button under a reply (`keep_reply`), and the page Kept with
//! those of all bots (`list_kept`), from which each is opened where it was said.

use crate::app::{App, COMPOSER};
use crate::controls::{self, Tip, words};
use crate::dots::Dotted;
use crate::forms::{self, Kind};
use crate::icons::{Glyph, sign};
use crate::pages;
use crate::resource::Resource;
use crate::text_size;
use crate::times;
use crate::tokens::*;
use crate::view::avatar;
use serde::Deserialize;
use serde_json::json;
use weft::motion::Motion;
use weft::{Align, Cursor, Cx, Edges, El, Role, col, el, row};

type V = El<App>;

const LISTED: &str = "kept:list";
const SEARCH: &str = "kept-search";

#[derive(Debug, Default)]
pub struct Page {
    /// What is searched for.
    words: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply {
    bot: String,
    conversation: String,
    title: String,
    seq: i64,
    at_ms: i64,
    snippet: String,
}

#[derive(Debug, Deserialize)]
struct Listed {
    kept: Vec<Reply>,
    more: bool,
}

fn resource(page: &Page) -> Resource {
    Resource::new(
        LISTED,
        "list_kept",
        json!({"text": page.words.trim()}),
        &["kept_changed", "history_changed", "conversations_changed"],
    )
}

/// The screen is shown: every kept reply, and the box is empty.
pub fn enter(app: &mut App) -> Vec<String> {
    app.kept.words.clear();
    app.state.watch(resource(&app.kept))
}

/// The button beside Copy and Read aloud; none in a chat that is off the record.
pub fn button(app: &App, id: i64, k: &Tokens) -> Option<V> {
    if (app.open_conversation_meta()).is_some_and(|c| c.ephemeral) {
        return None;
    }
    let kept = app.state.kept_replies.contains(&id);
    let (label, tip, glyph) = match kept {
        true => ("Let go", "Kept: press to let go", Glyph::BookmarkFull),
        false => (
            "Keep",
            "Keep: find this reply again on the page Kept",
            Glyph::Bookmark,
        ),
    };
    // A reply that is still being written is not kept: it could be taken back.
    let button = controls::tool(k, format!("keep-{id}"), label, glyph, !app.free()).tip(tip);
    Some(button.on_press(move |app: &mut App| {
        let lines = app.state.keep_reply(id, !kept);
        app.send_all(lines);
    }))
}

/// The sign beside a reply that is kept, in the sheet's padding.
pub fn ribbon(app: &App, id: i64, k: &Tokens) -> Option<V> {
    app.state.kept_replies.contains(&id).then(|| {
        col()
            .key(format!("kept-{id}"))
            .role(Role::Image)
            .label("Kept")
            .absolute()
            // Beside the first line: under the room over it, and in the middle of it.
            .top(SPACE_2 + (text_size::of(LEADING_CHAT) - ICON) / 2.0)
            .right(-(ICON + SPACE_1))
            .child(sign(Glyph::BookmarkFull, ICON, k.accent))
    })
}

pub fn view(app: &App, cx: &Cx, k: &Tokens) -> V {
    let header = pages::header(
        app,
        cx,
        k,
        pages::page_title(k, "Kept"),
        pages::line(k, "Replies you kept, from all your bots."),
        Vec::new(),
        None,
    );
    let search = forms::field(app, k, SEARCH, "Search what you kept", "")
        .value(&app.kept.words)
        .placeholder("Search")
        .max_len(100)
        .search()
        .on_change(|app: &mut App, _, new| {
            app.kept.words = new.to_owned();
            app.watch(resource(&app.kept));
        })
        .build(cx);
    col().grow(1.0).h(0.0).child(header).child(forms::page(
        "kept-page",
        THREAD_W,
        col()
            .gap(SPACE_4)
            .pad_xy(0.0, SPACE_2)
            .child(search)
            .child(body(app, k)),
    ))
}

fn body(app: &App, k: &Tokens) -> V {
    let pages = &app.state.pages;
    let mut page = col().gap(SPACE_2);
    if let Some(why) = pages.saves.error(LET_GO) {
        page = page.child(forms::error(k, why).key("kept-drop-error"));
    }
    // What is listed is then what was found before, and not for these words.
    if let Some(why) = pages.error(LISTED).filter(|_| pages.get(LISTED).is_some()) {
        page = page.child(forms::error(k, why).key("kept-list-error"));
    }
    let Some(listed) = app.state.pages.value::<Listed>(LISTED) else {
        let retry = app.state.pages.error(LISTED).map(|_| {
            row().child(
                forms::action(k, "kept-retry", "Try again", Kind::Fill, true, true)
                    .on_press(|app: &mut App| app.watch(resource(&app.kept))),
            )
        });
        return page
            .children(forms::loading(app, k, LISTED))
            .children(retry);
    };
    if listed.kept.is_empty() {
        let says = match app.kept.words.trim().is_empty() {
            true => "Press Keep under a reply, and it is here.",
            false => "No reply you kept has these words.",
        };
        return page.child(controls::empty(k, "kept-empty", Dotted::Note, says));
    }
    let rows = listed.kept.iter().map(|reply| line(app, k, reply));
    page.child(col().gap(SPACE_1).hover_group().children(rows))
        .children((listed.more).then(|| {
            let note = "The newest 200 are here. Search finds the others.";
            forms::note(k, note)
        }))
}

/// The bot, the chat and the day, and the first words of the reply; a press opens it where it was
/// said.
fn line(app: &App, k: &Tokens, reply: &Reply) -> V {
    let bot = app.state.bots.iter().find(|bot| bot.id == reply.bot);
    let name = bot.map_or(reply.bot.as_str(), |bot| bot.name.as_str());
    let when = times::day(&app.zone, reply.at_ms, app.now);
    let title = match reply.title.trim() {
        "" => "A chat",
        title => title,
    };
    let head = row()
        .gap(SPACE_2)
        .align(Align::Center)
        .child(
            words(name, SIZE_UI, LEADING, k.fg)
                .weight(500)
                .max_lines(1)
                .shrink(0.0),
        )
        .child(
            words(title, SIZE_SMALL, LEADING, k.fg_muted)
                .max_lines(1)
                .tooltip_when_cut()
                .w(0.0)
                .grow(1.0),
        )
        .child(words(&when, SIZE_SMALL, LEADING, k.fg_muted).shrink(0.0));
    let said = words(&reply.snippet, SIZE_UI, LEADING, k.fg).max_lines(3);
    let (of, conversation, seq) = (reply.bot.clone(), reply.conversation.clone(), reply.seq);
    let open = row()
        .key(format!("kept-open-{seq}"))
        .role(Role::Button)
        .label(format!("{name}, {title}, {when}: {}", reply.snippet))
        .gap(SPACE_2)
        .pad(SPACE_2)
        .radius(RADIUS_M)
        .hover_fill(k.bg_hover)
        .animate(Motion::ease(FAST))
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .align(Align::Start)
        .on_press_with(move |app: &mut App, act| {
            crate::talk::reach(app, act, &of, &conversation, seq);
            act.focus(COMPOSER);
        })
        .children(bot.map(|bot| avatar(bot, AVATAR, k)))
        .child(col().gap(NAME_GAP).w(0.0).grow(1.0).child(head).child(said));
    let (of, conversation) = (reply.bot.clone(), reply.conversation.clone());
    let busy = app.state.pages.saves.busy(LET_GO);
    let let_go = controls::tool(
        k,
        format!("kept-drop-{seq}"),
        "Let go",
        Glyph::BookmarkFull,
        busy,
    )
    .tip("Let go of this reply: it stays in its chat")
    .on_press(move |app: &mut App| {
        let fields = json!({"bot": of, "conversation": conversation, "seq": seq, "on": false});
        app.run(LET_GO, "keep_reply", fields, &[]);
    });
    // In the middle of the line with the name.
    let down = SPACE_2 + (LEADING - CONTROL_H_SMALL) / 2.0;
    row()
        .key(format!("kept-row-{seq}"))
        .gap(SPACE_1)
        .align(Align::Start)
        .child(open.w(0.0).grow(1.0))
        .child(
            el().pad_edges(Edges {
                top: down,
                ..Edges::default()
            })
            .child(let_go),
        )
}

const LET_GO: &str = "kept:let-go";
