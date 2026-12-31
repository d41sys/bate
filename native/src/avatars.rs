//! The faces a bot can have, by the name kept as its avatar: a mascot (the kit's characters, in
//! the bot's own colour) or one of the Solar Linear icons (stroke 1.8, `solar_icons_data.rs`),
//! drawn on the bot's wash of colour by `view::avatar`, and the choices of the picker.

use std::sync::LazyLock;
use weft::{
    Cap, Color, Cx, El, Icon, Path, Point, Rect, Role, Shadow, col, el, icon, path, text, wrap_row,
};
use weft_kit::{AiMascot, MascotLook, MascotState, StippleShape};

use crate::app::App;
use crate::controls::{self, Tip, words};
use crate::solar_icons_data::{SOLAR_AVATARS, SOLAR_STROKE};
use crate::tokens::*;

/// The side of a mascot shown large: the picker and the bot at work in a chat. The kit's
/// stippled characters need about this much.
pub const MASCOT_SIDE: f32 = 48.0;
/// The side of the mascot that greets in an empty conversation.
pub const MASCOT_GREETING: f32 = 64.0;
/// A cell of the picker's mascots; the figures keep a margin of their own inside it.
const MASCOT_CELL: f32 = MASCOT_SIDE;
/// Under this side the kit's grains turn to mud: the same silhouette is drawn filled.
const GRAINS_FROM: f32 = 40.0;

/// The mascots, in the order of the picker: the name kept as the avatar (at most 8 characters,
/// no icon's name; `window/ui/src/Avatar.tsx` draws the same), what a person reads, and the look.
pub const MASCOTS: [(&str, &str, MascotLook); 8] = [
    ("m-cat", "Cat", MascotLook::Stipple(StippleShape::Cat)),
    ("m-ghost", "Ghost", MascotLook::Stipple(StippleShape::Ghost)),
    (
        "m-sprout",
        "Sprout",
        MascotLook::Stipple(StippleShape::Sprout),
    ),
    ("m-drop", "Drop", MascotLook::Stipple(StippleShape::Drop)),
    ("m-blob", "Blob", MascotLook::Blob),
    ("m-orb", "Orb", MascotLook::Orb),
    ("m-bot", "Robot", MascotLook::Bot),
    ("m-ring", "Ring", MascotLook::Ring),
];

/// The look of the mascot of that name.
pub fn mascot_look(name: &str) -> Option<MascotLook> {
    MASCOTS
        .iter()
        .find(|(n, ..)| *n == name)
        .map(|(.., look)| *look)
}

/// What a mascot is doing. The default is at rest and still, as in every list.
#[derive(Clone, Copy, Default)]
pub struct Alive {
    pub state: MascotState,
    /// The person asked for less motion.
    pub reduced: bool,
    /// It looks at the pointer, wherever in the window that is.
    pub follows: bool,
}

impl Alive {
    /// At rest, but for its eyes.
    pub const LOOKING: Alive = Alive {
        state: MascotState::Idle,
        reduced: false,
        follows: true,
    };
}

/// The mascot `name` in a box of `side` px, in `tint`; none when `name` is not a mascot.
pub fn mascot<S: 'static>(
    name: &str,
    key: String,
    side: f32,
    tint: Color,
    k: &Tokens,
    alive: Alive,
) -> Option<El<S>> {
    let look = mascot_look(name)?;
    // The eyes on the body: light on a deep colour, the page's own on a pale one.
    let face = if 0.299 * tint.r + 0.587 * tint.g + 0.114 * tint.b < 0.65 {
        Color::WHITE
    } else {
        k.bg
    };
    let error = alive.state == MascotState::Error;
    let drawn = match look {
        MascotLook::Stipple(shape) if side < GRAINS_FROM => {
            let tint = if error { k.danger } else { tint };
            silhouette(shape, side, tint, face, alive)
        }
        _ => {
            let mut theme = theme(k.scheme);
            theme.colors.accent = tint;
            theme.colors.on_accent = face;
            // The grains play for as long as they are drawn in any state but rest: a failed
            // turn stays on the page, so its grains hold still.
            let stippled = matches!(look, MascotLook::Stipple(_));
            let reduced = alive.reduced || (stippled && error);
            let cx = Cx::new(&theme, (0.0, 0.0), 1.0, reduced);
            // The kit's figures do not all sit in the middle of their box.
            let lift = match look {
                MascotLook::Blob | MascotLook::Orb => -0.02,
                MascotLook::Bot => 0.04,
                _ => 0.0,
            };
            let built = AiMascot::new(key, "")
                .look(look)
                .size(side)
                .state(alive.state)
                .follows_pointer(alive.follows)
                .build(&cx);
            el().size(side, side)
                .child(built.translate(0.0, lift * side))
        }
    };
    // The bot's name is always beside it.
    Some(drawn.shrink(0.0).a11y_hidden(true))
}

/// A stippled mascot drawn small: its shape filled, with two eyes. The coordinates are the kit's
/// (`stipple.wgsl`): a box 1 across with its middle at 0.
fn silhouette<S: 'static>(
    shape: StippleShape,
    side: f32,
    tint: Color,
    face: Color,
    alive: Alive,
) -> El<S> {
    let error = alive.state == MascotState::Error;
    let at = |x: f32, y: f32| Point::new((x + 0.5) * side, (y + 0.5) * side);
    let oval = |x: f32, y: f32, rx: f32, ry: f32| {
        let c = at(x, y);
        Path::ellipse(Rect::new(
            c.x - rx * side,
            c.y - ry * side,
            2.0 * rx * side,
            2.0 * ry * side,
        ))
    };
    let polygon = |points: &[(f32, f32)]| {
        let mut p = Path::new();
        for (i, (x, y)) in points.iter().enumerate() {
            if i == 0 {
                p.move_to(at(*x, *y));
            } else {
                p.line_to(at(*x, *y));
            }
        }
        p.close();
        p
    };
    let (parts, (eye_x, eye_y)) = match shape {
        StippleShape::Cat => (
            vec![
                oval(0.0, 0.08, 0.39, 0.32),
                polygon(&[(-0.36, 0.02), (-0.32, -0.40), (-0.05, -0.19)]),
                polygon(&[(0.36, 0.02), (0.32, -0.40), (0.05, -0.19)]),
            ],
            (0.15, 0.07),
        ),
        StippleShape::Ghost => {
            let mut points: Vec<(f32, f32)> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::PI * (1.0 + i as f32 / 12.0);
                    (0.33 * a.cos(), -0.07 + 0.33 * a.sin())
                })
                .collect();
            // Three points of a hem, from the right side to the left.
            points.extend((0..=6).map(|i| {
                let y = if i % 2 == 0 { 0.40 } else { 0.28 };
                (0.33 - 0.11 * i as f32, y)
            }));
            (vec![polygon(&points)], (0.12, -0.05))
        }
        StippleShape::Sprout => (
            vec![
                oval(0.0, 0.15, 0.31, 0.28),
                polygon(&[(-0.035, 0.0), (-0.035, -0.28), (0.035, -0.28), (0.035, 0.0)]),
                polygon(&[
                    (0.0, -0.24),
                    (0.08, -0.39),
                    (0.22, -0.43),
                    (0.31, -0.39),
                    (0.22, -0.28),
                    (0.08, -0.23),
                ]),
                polygon(&[
                    (0.0, -0.24),
                    (-0.08, -0.39),
                    (-0.22, -0.43),
                    (-0.31, -0.39),
                    (-0.22, -0.28),
                    (-0.08, -0.23),
                ]),
            ],
            (0.12, 0.13),
        ),
        StippleShape::Drop => (
            vec![
                oval(0.0, 0.12, 0.31, 0.31),
                polygon(&[(0.0, -0.42), (0.27, -0.03), (-0.27, -0.03)]),
            ],
            (0.12, 0.12),
        ),
    };
    let layer = |e: El<S>| {
        e.view_box(Rect::new(0.0, 0.0, side, side))
            .size(side, side)
            .absolute()
            .left(0.0)
            .top(0.0)
    };
    let mut figure = el()
        .size(side, side)
        .children(parts.into_iter().map(|p| layer(path(p).path_fill(tint))));
    for x in [-eye_x, eye_x] {
        let eye = layer(if error {
            let d = 0.065;
            let mut cross = Path::new();
            cross
                .move_to(at(x - d, eye_y - d))
                .line_to(at(x + d, eye_y + d))
                .move_to(at(x + d, eye_y - d))
                .line_to(at(x - d, eye_y + d));
            path(cross)
                .path_stroke(face, side * 0.05)
                .stroke_cap(Cap::Round)
        } else {
            path(oval(x, eye_y, 0.065, 0.085)).path_fill(face)
        });
        figure = figure.child(if alive.follows {
            eye.toward_pointer(0.1 * side, 0.08 * side)
                .animate(controls::unfold())
        } else {
            eye
        });
    }
    figure
}

/// What the picker of a bot's face shows: the chosen avatar, the name its letter is of and the
/// colour its mascots are drawn in.
pub struct Picker<'a> {
    pub current: &'a str,
    pub name: &'a str,
    pub tint: Color,
}

/// `.icon-picker`: the mascots, then the first letter of the name or one of the icons; the chosen
/// one is ringed. `key` names a cell (`icon-<name>`, `icon-letter`) and the whole (`icons`).
pub fn picker(
    k: &Tokens,
    shown: Picker<'_>,
    key: impl Fn(&str) -> String,
    pick: impl Fn(&mut App, &str) + Clone + 'static,
) -> El<App> {
    let cell = |choice: &str, label: &str, side: f32| {
        let on = choice == shown.current;
        let slug = if choice.is_empty() { "letter" } else { choice };
        let mut cell = controls::button(k, key(&format!("icon-{slug}")), label, false)
            .checked(on)
            .size(side, side)
            .center()
            .radius(RADIUS_M)
            .fill(if on { k.bg_current } else { k.fill() })
            .hover_fill(if on { k.bg_current } else { k.fill_hover() })
            .tip(label);
        if on {
            cell = cell.shadow(Shadow::inset(0.0, 0.0, 0.0, SPACE_0, k.ink));
        }
        let (pick, picked) = (pick.clone(), choice.to_owned());
        cell.on_press(move |app: &mut App| pick(app, &picked))
    };
    let group = |name: &str, label: &str| {
        wrap_row()
            .key(key(name))
            .gap(SPACE_1)
            .line_gap(SPACE_1)
            .role(Role::Group)
            .label(label)
    };
    let heading = |says: &str| words(says, SIZE_SMALL, LEADING_SMALL, k.fg_muted);

    let mascots = group("mascots", "Mascots").children(MASCOTS.iter().map(|(name, label, _)| {
        let drawn = mascot(
            name,
            key(&format!("face-{name}")),
            MASCOT_SIDE,
            shown.tint,
            k,
            Alive::default(),
        );
        cell(name, label, MASCOT_CELL).children(drawn)
    }));
    let letter = shown
        .name
        .trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "A".to_owned());
    let mut icons = group("icons", "Icon");
    for choice in std::iter::once("").chain(names()) {
        let label = if choice.is_empty() {
            "First letter"
        } else {
            choice
        };
        let cell = cell(choice, label, CONTROL_H);
        icons = icons.child(match sign(choice, ICON, false, k.fg) {
            Some(sign) => cell.child(sign),
            None => cell.child(
                text(letter.clone())
                    .font_size(SIZE_UI)
                    .line_height(LEADING)
                    .weight(WEIGHT_STRONG)
                    .color(k.fg),
            ),
        });
    }
    let part = |title: &str, cells: El<App>| col().gap(NAME_GAP).child(heading(title)).child(cells);
    col()
        .gap(SPACE_3)
        .child(part("Mascots", mascots))
        .child(part("Letter or icon", icons))
}

/// The names of the icons, in the order of the picker.
pub fn names() -> impl Iterator<Item = &'static str> {
    SOLAR_AVATARS.iter().map(|(name, _)| *name)
}

/// Whether `name` is the name of one of the icons.
pub fn has(name: &str) -> bool {
    SOLAR_AVATARS.iter().any(|(n, _)| *n == name)
}

fn svg(body: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" \
         stroke=\"#000\" stroke-width=\"{SOLAR_STROKE}\" stroke-linecap=\"round\" \
         stroke-linejoin=\"round\">{body}</svg>"
    )
}

/// Each Solar Linear bot icon parsed once and shared.
fn drawn() -> &'static [Icon] {
    static SET: LazyLock<Vec<Icon>> = LazyLock::new(|| {
        SOLAR_AVATARS
            .iter()
            .map(|(name, body)| {
                Icon::from_svg(&format!("bot-icon-{name}"), &svg(body))
                    .expect("a Solar avatar drawing is valid SVG")
            })
            .collect()
    });
    &SET
}

/// The icon `name` as an element of `size` px in `color`; none when `name` is not one of the
/// icons. (`_on_face` is retained for signature compatibility — Solar Linear uses stroke 1.8
/// consistently on both faces and the icon picker.)
pub fn sign<S>(name: &str, size: f32, _on_face: bool, color: Color) -> Option<El<S>> {
    let at = SOLAR_AVATARS.iter().position(|(n, _)| *n == name)?;
    Some(icon(drawn()[at].clone()).size(size).color(color).el())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_solar_linear_avatar_parses() {
        assert_eq!(drawn().len(), 25);
        assert!(has("bot"));
        assert!(!has("constructor"));
    }

    /// The service keeps at most 8 characters, and a name says one thing only.
    #[test]
    fn a_mascots_name_fits_an_avatar_and_is_no_icons() {
        for (i, (name, ..)) in MASCOTS.iter().enumerate() {
            assert!(name.chars().count() <= 8, "{name}");
            assert!(!has(name), "{name} is an icon's name");
            assert!(MASCOTS[..i].iter().all(|(n, ..)| n != name), "{name}");
        }
        assert!(mascot_look("sprout").is_none(), "that is an icon");
    }
}
