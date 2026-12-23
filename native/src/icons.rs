//! The Solar Linear signs the window draws: 16 px, a 1.8 px line, in the colour of the words
//! beside them (`solar_icons_data`, generated from `@iconify-json/solar`).

use std::sync::LazyLock;
use weft::{Color, El, Icon, icon};

use crate::solar_icons_data::{SOLAR_GLYPHS, SOLAR_STROKE};
use crate::tokens::ICON;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    ArrowUp,
    Stop,
    Folder,
    NewConversation,
    ChevronRight,
    ChevronDown,
    Circle,
    CircleDot,
    CircleCheck,
    CircleAlert,
    Copy,
    Inbox,
    Clock,
    X,
    Retry,
    Pencil,
    Fork,
    Speaker,
    Plus,
    Check,
    Pin,
    Ellipsis,
    Eye,
    EyeOff,
    Paperclip,
    Gear,
    Blocks,
    CalendarClock,
    ArrowDown,
    ChevronUp,
    FileText,
    ListChecks,
    Search,
    PenLine,
    Mic,
    External,
}

const ALL: &[Glyph] = &[
    Glyph::ArrowUp,
    Glyph::Stop,
    Glyph::Folder,
    Glyph::NewConversation,
    Glyph::ChevronRight,
    Glyph::ChevronDown,
    Glyph::Circle,
    Glyph::CircleDot,
    Glyph::CircleCheck,
    Glyph::CircleAlert,
    Glyph::Copy,
    Glyph::Inbox,
    Glyph::Clock,
    Glyph::X,
    Glyph::Retry,
    Glyph::Pencil,
    Glyph::Fork,
    Glyph::Speaker,
    Glyph::Plus,
    Glyph::Check,
    Glyph::Pin,
    Glyph::Ellipsis,
    Glyph::Eye,
    Glyph::EyeOff,
    Glyph::Paperclip,
    Glyph::Gear,
    Glyph::Blocks,
    Glyph::CalendarClock,
    Glyph::ArrowDown,
    Glyph::ChevronUp,
    Glyph::FileText,
    Glyph::ListChecks,
    Glyph::Search,
    Glyph::PenLine,
    Glyph::Mic,
    Glyph::External,
];

impl Glyph {
    fn name(self) -> &'static str {
        match self {
            Glyph::ArrowUp => "arrow-up",
            Glyph::Stop => "stop",
            Glyph::Folder => "folder",
            Glyph::NewConversation => "new-conversation",
            Glyph::ChevronRight => "chevron-right",
            Glyph::ChevronDown => "chevron-down",
            Glyph::Circle => "circle",
            Glyph::CircleDot => "circle-dot",
            Glyph::CircleCheck => "circle-check",
            Glyph::CircleAlert => "circle-alert",
            Glyph::Copy => "copy",
            Glyph::Inbox => "inbox",
            Glyph::Clock => "clock",
            Glyph::X => "x",
            Glyph::Retry => "rotate-ccw",
            Glyph::Pencil => "pencil",
            Glyph::Fork => "git-fork",
            Glyph::Speaker => "volume-2",
            Glyph::Plus => "plus",
            Glyph::Check => "check",
            Glyph::Pin => "pin",
            Glyph::Ellipsis => "ellipsis",
            Glyph::Eye => "eye",
            Glyph::EyeOff => "eye-off",
            Glyph::Paperclip => "paperclip",
            Glyph::Gear => "settings",
            Glyph::Blocks => "blocks",
            Glyph::CalendarClock => "calendar-clock",
            Glyph::ArrowDown => "arrow-down",
            Glyph::ChevronUp => "chevron-up",
            Glyph::FileText => "file-text",
            Glyph::ListChecks => "list-checks",
            Glyph::Search => "search",
            Glyph::PenLine => "pen-line",
            Glyph::Mic => "mic",
            Glyph::External => "external-link",
        }
    }

    fn body(self) -> &'static str {
        // A stop is a filled square: the set's outline reads as a box to tick.
        if self == Glyph::Stop {
            return "<rect x=\"5.5\" y=\"5.5\" width=\"13\" height=\"13\" rx=\"2.5\" fill=\"#000\"/>";
        }
        let name = self.name();
        SOLAR_GLYPHS
            .iter()
            .find_map(|(k, v)| (*k == name).then_some(*v))
            .expect("every Glyph is generated in solar_icons_data")
    }

    fn svg(self) -> String {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" \
             stroke=\"#000\" stroke-width=\"{SOLAR_STROKE}\" stroke-linecap=\"round\" \
             stroke-linejoin=\"round\">{}</svg>",
            self.body()
        )
    }

    pub(crate) fn drawn(self) -> Icon {
        static SET: LazyLock<Vec<Icon>> = LazyLock::new(|| {
            ALL.iter()
                .map(|g| Icon::from_svg(g.name(), &g.svg()).expect("a Solar drawing is valid SVG"))
                .collect()
        });
        let at = ALL.iter().position(|g| *g == self).expect("in ALL");
        SET[at].clone()
    }
}

/// The sign as an element of `size` px, tinted `color`.
pub fn sign<S>(glyph: Glyph, size: f32, color: Color) -> El<S> {
    icon(glyph.drawn()).size(size).color(color).el()
}

/// The sign at the size of every icon (`--icon`).
pub fn sign_icon<S>(glyph: Glyph, color: Color) -> El<S> {
    sign(glyph, ICON, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_solar_linear_glyph_parses_at_stroke_1_8() {
        assert!((SOLAR_STROKE - 1.8).abs() < f32::EPSILON);
        assert_eq!(ALL.len(), SOLAR_GLYPHS.len());
        for &g in ALL {
            let _ = g.drawn();
        }
    }
}
