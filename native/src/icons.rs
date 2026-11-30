//! The signs the window draws: 16 px, a 1.75 px line, in the colour of the words beside them.

use std::sync::LazyLock;
use weft::{Color, El, Icon, icon};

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
}

const ALL: [Glyph; 14] = [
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
        }
    }

    fn body(self) -> &'static str {
        match self {
            Glyph::ArrowUp => r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#,
            Glyph::Stop => r##"<rect x="6.5" y="6.5" width="11" height="11" rx="2" fill="#000"/>"##,
            Glyph::Folder => {
                r#"<path d="M3.5 7.5a2 2 0 0 1 2-2H9l2 2.5h7.5a2 2 0 0 1 2 2v7.5a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/>"#
            }
            Glyph::NewConversation => {
                r#"<path d="M12 4H7a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-5"/><path d="M17.5 3.5a2.1 2.1 0 0 1 3 3L12 15l-4 1 1-4z"/>"#
            }
            Glyph::ChevronRight => r#"<path d="M9 6l6 6-6 6"/>"#,
            Glyph::ChevronDown => r#"<path d="M6 9l6 6 6-6"/>"#,
            Glyph::Circle => r#"<circle cx="12" cy="12" r="9"/>"#,
            Glyph::CircleDot => {
                r##"<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3" fill="#000"/>"##
            }
            Glyph::CircleCheck => {
                r#"<circle cx="12" cy="12" r="9"/><path d="M8.5 12.5l2.5 2.5 4.5-5"/>"#
            }
            Glyph::CircleAlert => {
                r#"<circle cx="12" cy="12" r="9"/><path d="M12 7.5v5M12 16.2h.01"/>"#
            }
            Glyph::Copy => {
                r#"<rect x="8" y="8" width="13" height="13" rx="2"/><path d="M4 16a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2"/>"#
            }
            Glyph::Inbox => {
                r#"<path d="M22 12h-6l-2 3h-4l-2-3H2"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>"#
            }
            Glyph::Clock => r#"<circle cx="12" cy="12" r="10"/><path d="M12 6v6l4 2"/>"#,
            Glyph::X => r#"<path d="M18 6 6 18M6 6l12 12"/>"#,
        }
    }

    fn svg(self) -> String {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"none\" \
             stroke=\"#000\" stroke-width=\"1.75\" stroke-linecap=\"round\" \
             stroke-linejoin=\"round\">{}</svg>",
            self.body()
        )
    }

    fn drawn(self) -> Icon {
        static SET: LazyLock<Vec<Icon>> = LazyLock::new(|| {
            ALL.iter()
                .map(|g| Icon::from_svg(g.name(), &g.svg()).expect("a drawing is valid SVG"))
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
