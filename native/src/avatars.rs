//! The Solar Linear icons (stroke 1.8) a bot can have, by the name kept as its avatar
//! (`icons.ts` / `solar_icons_data.rs`): drawn on the bot's wash of colour by `view::avatar`
//! (`.avatar svg.solar`), and as the choices of the icon picker (`.icon-picker`).

use std::sync::LazyLock;
use weft::{Color, El, Icon, icon};

use crate::solar_icons_data::{SOLAR_AVATARS, SOLAR_STROKE};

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
}
