//! Signs drawn in dots, on the grid of the grip in the corner of a text area: dots of 2 px, one
//! every 4. They are for a place with nothing in it and for what is dragged; a sign beside words
//! is a line drawing (`icons`), which reads at the size of the words.

use crate::app::App;
use crate::tokens::Tokens;
use std::fmt::Write as _;
use std::sync::LazyLock;
use weft::{Color, El, Icon, col, el, icon};

type V = El<App>;

/// How wide a dot is, and how far it is from the next.
const DOT: f32 = 2.0;
/// How far the middle of a dot is from the middle of the next.
const STEP: f32 = 4.0;
/// How many dots a sign has across and down.
const SIDE: usize = 9;

/// What a sign shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dotted {
    Folder,
    Blocks,
    Chat,
    Note,
}

const SIGNS: [(Dotted, &str, [&str; SIDE]); 4] = [
    (
        Dotted::Folder,
        "dotted-folder",
        [
            ".........",
            "####.....",
            "#...#####",
            "#.......#",
            "#.......#",
            "#.......#",
            "#.......#",
            "#########",
            ".........",
        ],
    ),
    (
        Dotted::Blocks,
        "dotted-blocks",
        [
            "####.####",
            "#..#.#..#",
            "#..#.#..#",
            "####.####",
            ".........",
            "####.####",
            "#..#.#..#",
            "#..#.#..#",
            "####.####",
        ],
    ),
    (
        Dotted::Chat,
        "dotted-chat",
        [
            ".#######.",
            "#.......#",
            "#.......#",
            "#.#.#.#.#",
            "#.......#",
            "#.......#",
            ".#######.",
            "..#......",
            ".#.......",
        ],
    ),
    (
        Dotted::Note,
        "dotted-note",
        [
            ".######..",
            ".#....##.",
            ".#.....#.",
            ".#.###.#.",
            ".#.....#.",
            ".#.###.#.",
            ".#.....#.",
            ".#.....#.",
            ".#######.",
        ],
    ),
];

/// The dots of `rows` that are `on` (`#`), or the others.
fn drawn(name: &str, rows: &[&str; SIDE], on: bool) -> Icon {
    let side = STEP * (SIDE - 1) as f32 + DOT;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {side} {side}\" fill=\"#000\">"
    );
    for (y, row) in rows.iter().enumerate() {
        for (x, _) in row.bytes().enumerate().filter(|(_, b)| (*b == b'#') == on) {
            let at = |n: usize| STEP * n as f32 + DOT / 2.0;
            let _ = write!(
                svg,
                "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"/>",
                at(x),
                at(y),
                DOT / 2.0
            );
        }
    }
    svg.push_str("</svg>");
    Icon::from_svg(name, &svg).expect("circles are a valid SVG")
}

/// The sign `of`: its dots in the quiet ink, on a field of dots that are hardly there.
pub fn sign(k: &Tokens, of: Dotted) -> V {
    static SET: LazyLock<Vec<[Icon; 2]>> = LazyLock::new(|| {
        SIGNS
            .iter()
            .map(|(_, name, rows)| {
                [
                    drawn(&format!("{name}-field"), rows, false),
                    drawn(name, rows, true),
                ]
            })
            .collect()
    });
    let at = SIGNS
        .iter()
        .position(|(sign, ..)| *sign == of)
        .expect("every sign is drawn");
    let side = STEP * (SIDE - 1) as f32 + DOT;
    let layer = |shape: &Icon, color: Color| {
        icon(shape.clone())
            .size(side)
            .color(color)
            .el()
            .absolute()
            .left(0.0)
            .top(0.0)
    };
    el().size(side, side)
        .shrink(0.0)
        .child(layer(&SET[at][0], k.border))
        .child(layer(&SET[at][1], k.fg_muted))
}

/// The dots of a handle that is dragged sideways: a short column of them.
pub fn grip(k: &Tokens) -> V {
    col()
        .shrink(0.0)
        .gap(STEP - DOT)
        .children((0..5).map(|_| el().size(DOT, DOT).radius(DOT / 2.0).fill(k.fg_muted)))
}
