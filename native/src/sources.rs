//! Under a reply that used the web: the pages it rests on (`sources` of the transcript), shut
//! until the person opens them.

use crate::app::{App, open_link};
use crate::controls::{self, Tip};
use crate::icons::{Glyph, sign};
use crate::reveal::mark_plain;
use crate::tokens::*;
use crate::view::{FOLD_IN, fold_head};
use proto::sources::Source;
use weft::{Act, Align, Cursor, Role, col, row, text};

type V = weft::El<App>;

/// The width of the sites' column, so that the titles start on one line.
const SITE_W: f32 = 168.0;

/// `id` is the item's own, which the fold is kept under as a run's is.
pub(crate) fn fold(app: &App, id: i64, sources: &[Source], k: &Tokens) -> V {
    let open = app.runs.get(&id).copied().unwrap_or(false);
    let words = format!("Sources · {}", sources.len());
    let head = fold_head(
        Some(sign(Glyph::External, 14.0, k.fg_muted)),
        &words,
        open,
        k,
    )
    .align_self(Align::Start);
    controls::fold(
        format!("sources-{id}"),
        head,
        open,
        move |app: &mut App, to| {
            app.runs.insert(id, to);
        },
        || {
            let rows = (sources.iter().enumerate()).map(|(at, s)| line(id, at, s, k));
            col().shrink(0.0).pad_xy(SPACE_4, 0.0).children(rows)
        },
    )
    .margin_start(-FOLD_IN)
}

fn line(id: i64, at: usize, source: &Source, k: &Tokens) -> V {
    let url = mark_plain(&source.url);
    let site = mark_plain(source.site());
    // A page that gives itself no title is said by its address.
    let title = match source.title.as_str() {
        "" => url.clone(),
        title => mark_plain(title),
    };
    let said = format!("{title}, {site}");
    let to = source.url.clone();
    let words = |s: String, color| {
        text(s)
            .max_lines(1)
            .font_size(SIZE_UI)
            .line_height(LEADING)
            .color(color)
    };
    row()
        .key(format!("source-{id}-{at}"))
        .role(Role::Link)
        .label(said)
        .tip(url)
        .gap(SPACE_3)
        .pad_xy(SPACE_2, SPACE_0)
        .min_h(CONTROL_H)
        .min_w(0.0)
        .radius(RADIUS_M)
        .align(Align::Center)
        .hover_fill(k.bg_hover)
        .cursor(Cursor::Pointer)
        .focusable()
        .focus_ring(k.accent)
        .child(words(site, k.fg_muted).w(SITE_W).shrink(0.0))
        .child(words(title, k.fg).shrink(1.0).min_w(0.0))
        .on_press_with(move |_: &mut App, act: &mut Act| open_link(act, &to))
}
